//! The template lane's frame: one build of a declared template tree, from `view` to a
//! presented scene.
//!
//! The lane owns the node model, the router and the animation store, and paints through a
//! [`SurfaceHost`] shared with every other lane. It knows nothing about windows or pacing:
//! the process runner and the standalone session hand it a size, a clock and events.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::foundation::collections::{FastMap, FastSet};
use ui_core::input::edit::{EditorCommand, TextMovement};
use ui_core::input::scroll::{ScrollInput, ScrollPhase};
use ui_core::layout::engine::LayoutStore;
use ui_core::layout::taffy::TaffyLayout;
use ui_core::layout::{Clip, Overflow};
use ui_core::{
    AnimStore, Constraints, CursorIcon, CursorShape, Cx, Event, Id, LayoutEngine, NodeId, Point,
    Reconciler, Rect, Router, Sense, SharedSignals, Size, TextBlock, TextMeasure,
};

use crate::clipboard::ClipboardCommand;
use crate::host_output::HostOutput;
use crate::present::{CanvasFrame, PresentStats, PresentTarget, SceneTarget};
use crate::scroll::{ScrollAxis, ScrollGesture, ScrollPan, ScrollState, ScrollbarGeometry};
use crate::surface::SurfaceHost;
use crate::text_pass::TextPass;

/// Measures through the pass paint draws with, so a wrap is the one the glyphs land in.
struct SurfaceMeasure(Rc<RefCell<TextPass>>);

impl TextMeasure for SurfaceMeasure {
    fn layout(&mut self, block: &TextBlock, max_width: f32) -> Arc<ui_core::InlineLayout> {
        self.0.borrow_mut().layout(block, max_width)
    }

    fn intrinsic(&mut self, block: &TextBlock) -> (Size, Size) {
        self.0.borrow_mut().intrinsic(block)
    }
}

/// The cursor the node under the pointer asks for, through its ancestors.
fn cursor_for(reconciler: &Reconciler, hit: Option<NodeId>) -> CursorShape {
    let mut next = hit;
    while let Some(id) = next {
        let Some(node) = reconciler.node(id) else {
            break;
        };
        if let Some(shape) = node.cursor() {
            return shape;
        }
        next = node.parent;
    }
    CursorShape::Arrow
}

/// The routing facts whose change can alter a declaration or a selector match.
#[derive(PartialEq)]
struct RouteKey {
    hovered: Option<NodeId>,
    pressed: Option<NodeId>,
    focused: Option<NodeId>,
    focus_visible: bool,
    captured: Option<NodeId>,
    dragging: bool,
    drag_target: Option<NodeId>,
    shortcut: Option<(NodeId, ui_core::ShortcutId)>,
}

struct EditorViewport {
    editor: ui_core::input::edit::Editor,
    motion: ScrollState,
    vertical: Option<((u64, u64), f32)>,
    minimum: Point,
    maximum: Point,
    version: (u64, u64),
    configuration: u64,
    focused: bool,
    reveal: bool,
    reveal_requested: bool,
    size: Size,
    content_size: Size,
}

impl EditorViewport {
    fn offset(&self) -> Point {
        let offset = self.motion.visual_offset();
        self.minimum + Point::new(offset.x, offset.y)
    }

    fn jump(&mut self, offset: Point) {
        self.motion.clear_feedback(true, true);
        self.motion.jump(ui_core::input::scroll::ScrollOffset {
            x: (offset.x - self.minimum.x).clamp(0.0, self.maximum.x - self.minimum.x),
            y: (offset.y - self.minimum.y).clamp(0.0, self.maximum.y - self.minimum.y),
        });
    }
}

struct EditorSelection {
    stamp: ui_core::input::edit::EditStamp,
    base: SelectionBase,
    pointer: Point,
    sampled: f64,
}

struct EditorGeometry {
    text: ui_core::text::TextGeometry,
    transform: ui_core::render::draw::Transform,
    clip: Rect,
}

#[derive(Clone, Copy)]
enum SelectionGranularity {
    Grapheme,
    Word,
    Paragraph,
}

#[derive(Clone, Copy)]
struct SelectionBase {
    range: ui_core::TextSelection,
    granularity: SelectionGranularity,
}

impl SelectionBase {
    fn unit(
        text: &str,
        position: ui_core::TextPosition,
        granularity: SelectionGranularity,
        multiline: bool,
    ) -> ui_core::TextSelection {
        let range = match granularity {
            SelectionGranularity::Grapheme => return ui_core::TextSelection::collapsed(position),
            SelectionGranularity::Word => ui_core::text::text_input::word_at(text, position.offset),
            SelectionGranularity::Paragraph if !multiline => 0..text.len(),
            SelectionGranularity::Paragraph => {
                let mut start = 0;
                let mut characters = text.char_indices().peekable();
                let mut end = text.len();
                while let Some((offset, character)) = characters.next() {
                    if !matches!(
                        character,
                        '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
                    ) {
                        continue;
                    }
                    let mut boundary = offset + character.len_utf8();
                    if character == '\r' && characters.peek().is_some_and(|(_, next)| *next == '\n')
                    {
                        characters.next();
                        boundary += 1;
                    }
                    if position.offset < boundary {
                        end = boundary;
                        break;
                    }
                    start = boundary;
                }
                start..end
            }
        };
        if range.is_empty() {
            ui_core::TextSelection::collapsed(range.start)
        } else {
            ui_core::TextSelection::new(
                range.start,
                ui_core::TextPosition::new(range.end, ui_core::TextAffinity::Upstream),
            )
        }
    }

    fn extend(
        self,
        text: &str,
        position: ui_core::TextPosition,
        multiline: bool,
    ) -> ui_core::TextSelection {
        if matches!(self.granularity, SelectionGranularity::Grapheme) {
            return ui_core::TextSelection::new(self.range.anchor, position);
        }
        let target = Self::unit(text, position, self.granularity, multiline);
        if target.anchor.offset < self.range.anchor.offset {
            ui_core::TextSelection::new(self.range.caret, target.anchor)
        } else {
            ui_core::TextSelection::new(
                self.range.anchor,
                if target.caret.offset > self.range.caret.offset {
                    target.caret
                } else {
                    self.range.caret
                },
            )
        }
    }
}

struct EditorScrollbarDrag {
    node: NodeId,
    editor: ui_core::input::edit::Editor,
    axis: ScrollAxis,
    grab: f32,
}

struct CaretBlink {
    node: NodeId,
    editor: ui_core::input::edit::Editor,
    version: (u64, u64),
    text_digest: u64,
    started: f64,
    deadline: Option<f64>,
}

enum WaitingScroll {
    Operation(ui_core::input::scroll::request::ScrollOperation, NodeId),
    Declaration(ui_core::cx::ScrollRequest, NodeId),
}

enum ImeOwner {
    Editor {
        node: NodeId,
        editor: ui_core::input::edit::Editor,
        revision: (u64, u64),
    },
    Embedded {
        node: NodeId,
        target: ui_core::input::embedded::EmbeddedTarget,
    },
}

/// The template lane for one window: its node model, routing, animation and surface.
fn straight_rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    bgra.extend_from_slice(rgba.as_chunks::<4>().1);
    bgra
}

/// Space a focus reveal keeps for the 2px ring and its 2px offset.
const FOCUS_RING_PAD: f32 = 4.0;

pub struct TemplateFrame {
    committed_viewport: Option<((u32, u32), f32)>,
    scene_pending: bool,
    engine: TaffyLayout<SurfaceMeasure>,
    reconciler: Reconciler,
    router: Router,
    anim: AnimStore,
    signals: SharedSignals,
    surface: SurfaceHost,
    pointer: Option<Point>,
    /// Where an operating-system drag last reported its pointer.
    ///
    /// A drag session does not send pointer motion, so this is the only live position for
    /// edge scrolling and for a wheel that arrives while the drag holds the pointer.
    drag_pointer: Option<Point>,
    cursor: CursorIcon,
    /// This frame's canvases, resolved during the build and handed to the presenter.
    canvases: Vec<CanvasFrame>,
    /// Input models need synchronization before geometry and paint consume them.
    input_pending: bool,
    geometry_pending: bool,
    /// A router fact moved; its readers re-declare and the style pass reruns.
    routing_changed: bool,
    /// The focus the last build revealed, so a `handle` move still scrolls.
    revealed_focus: Option<ui_core::NodeId>,
    /// Something in the node model is still travelling.
    animating: bool,
    /// Input is held by a modal above this window.
    blocked: bool,
    native_focused: bool,
    output: HostOutput,
    /// The clock the last build read, for the animation store.s own deadlines.
    now: f64,
    /// The style pass this lane runs after reconcile, when the app installed one.
    style_resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
    /// The root environment the style pass and providers inherit from.
    style_env: Option<Arc<ui_core::Env>>,
    /// Engine-owned scroll offsets per `SCROLL_OWNED` container, keyed by declaration path
    /// so a re-declared node keeps where the wheel left it.
    scrolls: FastMap<Id, ScrollState>,
    waiting_scrolls: Vec<WaitingScroll>,
    collection_alignments: FastMap<NodeId, ui_core::input::scroll::request::ScrollOperation>,
    pan: Option<ScrollPan>,
    /// Scrollers a wheel or reveal moved since the build last read their geometry.
    scrolled_since: FastSet<Id>,
    ime: crate::present::ImeState,
    ime_binding: Option<ImeOwner>,
    ime_reset_generation: u64,
    text_session: Option<ui_core::input::ime::TextSessionId>,
    scale: f32,
    native_drag: Option<crate::session::NativeDrag>,
    panel_views: Vec<(
        ui_core::NodeId,
        ui_core::render::draw::DrawList,
        ui_core::render::draw::CompositionList,
    )>,
    editor_versions: Vec<(ui_core::input::edit::Editor, (u64, u64))>,
    edit_results: Vec<ui_core::input::edit::InputEditResult>,
    pastes: FastMap<crate::clipboard::ClipboardRequestId, ui_core::input::edit::EditStamp>,
    embedded_pastes:
        FastMap<crate::clipboard::ClipboardRequestId, ui_core::input::embedded::EmbeddedTarget>,
    drag_finished: Option<(u64, Option<ui_core::DropEffect>)>,
    clipboard_reads: FastMap<
        crate::clipboard::ClipboardRequestId,
        ui_core::input::clipboard::ClipboardReadOperation,
    >,
    editor_offsets: FastMap<NodeId, EditorViewport>,
    editor_geometry: FastMap<NodeId, EditorGeometry>,
    editor_selection: Option<EditorSelection>,
    editor_click: Option<ui_core::input::edit::EditStamp>,
    editor_scrollbar: Option<EditorScrollbarDrag>,
    caret_blink: Option<CaretBlink>,
}

impl TemplateFrame {
    /// A lane painting through `surface`'s text, over the process's signal store.
    pub fn new(surface: SurfaceHost, signals: SharedSignals) -> Self {
        let engine = TaffyLayout::new(SurfaceMeasure(Rc::clone(surface.text())));
        Self {
            committed_viewport: None,
            scene_pending: false,
            engine,
            reconciler: Reconciler::new(),
            router: Router::new(),
            anim: AnimStore::new(),
            signals,
            surface,
            pointer: None,
            drag_pointer: None,
            cursor: CursorIcon::Shape(CursorShape::Arrow),
            canvases: Vec::new(),
            input_pending: true,
            geometry_pending: true,
            routing_changed: false,
            revealed_focus: None,
            animating: false,
            blocked: false,
            native_focused: true,
            output: HostOutput::default(),
            now: 0.0,
            style_resolver: None,
            style_env: None,
            scrolls: FastMap::default(),
            waiting_scrolls: Vec::new(),
            collection_alignments: FastMap::default(),
            pan: None,
            scrolled_since: FastSet::default(),
            ime: crate::present::ImeState::default(),
            ime_binding: None,
            ime_reset_generation: 0,
            text_session: None,
            scale: 1.0,
            panel_views: Vec::new(),
            editor_versions: Vec::new(),
            edit_results: Vec::new(),
            pastes: FastMap::default(),
            embedded_pastes: FastMap::default(),
            drag_finished: None,
            native_drag: None,
            clipboard_reads: FastMap::default(),
            editor_offsets: FastMap::default(),
            editor_geometry: FastMap::default(),
            editor_selection: None,
            editor_click: None,
            editor_scrollbar: None,
            caret_blink: None,
        }
    }

    /// A lane over a fresh surface measuring through `text`.
    pub fn with_text(text: Rc<RefCell<TextPass>>, signals: SharedSignals) -> Self {
        Self::new(SurfaceHost::with_text(text), signals)
    }

    pub fn set_pointer_timing(&mut self, timing: crate::host::PointerTiming) {
        self.router.set_pointer_timing(timing);
    }

    pub fn surface(&self) -> &SurfaceHost {
        &self.surface
    }

    pub fn surface_mut(&mut self) -> &mut SurfaceHost {
        &mut self.surface
    }

    pub fn set_panel_surfaces(&mut self, enabled: bool) {
        self.reconciler.set_panel_surfaces(enabled);
    }

    pub(crate) fn configure_popup(&mut self, node: NodeId, rectangle: Rect) -> bool {
        let changed = self.reconciler.configure_popup(node, rectangle);
        self.scene_pending |= changed;
        changed
    }

    pub fn set_output_bounds(&mut self, bounds: Option<ui_core::Rect>) {
        self.reconciler.set_output_bounds(bounds);
    }

    pub fn platform_panels(&self) -> &[ui_core::layout::PlatformPanel] {
        self.reconciler.platform_panels()
    }

    pub fn panel_parent(&self, node: ui_core::NodeId) -> Option<ui_core::NodeId> {
        self.reconciler.panel_parent(node)
    }

    pub fn panel_on_platform(&self, node: ui_core::NodeId) -> bool {
        self.reconciler.panel_on_platform(node)
    }

    pub(crate) fn set_panel_presentation(&mut self, node: ui_core::NodeId, platform: bool) {
        self.reconciler.set_panel_presentation(node, platform);
        self.scene_pending = true;
    }

    pub fn panel_painted(&self, node: ui_core::NodeId) -> bool {
        self.panel_views.iter().any(|(id, _, _)| *id == node)
    }

    pub fn present_panel(
        &self,
        node: ui_core::NodeId,
        target: &mut dyn crate::present::SceneTarget,
    ) -> Result<crate::present::PresentStats, String> {
        let Some(permit) = target.acquire_frame() else {
            return Err("the panel target is not ready for submission".into());
        };
        let _lease = permit.begin();
        let Some((_, list, compositions)) = self.panel_views.iter().find(|(id, _, _)| *id == node)
        else {
            return Err("the panel is not in this frame".into());
        };
        let text = self.surface.text().borrow();
        target.present_scene_with_compositions(
            list,
            &text,
            &ui_core::render::damage::Damage::Full,
            &[],
            compositions,
        )
    }

    pub(crate) fn dismiss_panel(&mut self, node: ui_core::NodeId) -> bool {
        let dismissed = self.reconciler.dismiss_popup_surface(node);
        self.scene_pending |= dismissed;
        dismissed
    }

    pub fn signals(&self) -> &SharedSignals {
        &self.signals
    }

    /// Attach the task scope local component work runs in.
    pub fn attach_tasks(&mut self, tasks: ui_core::TaskScope) {
        self.reconciler.attach_tasks(tasks);
    }

    /// Live nodes this frame, held ones included.
    pub fn node_count(&self) -> usize {
        self.reconciler.node_count()
    }

    /// Borrow the committed tree relations without requesting a frame.
    pub fn inspect(&self) -> ui_core::tree::inspect::Inspector<'_> {
        self.reconciler.inspect()
    }

    /// The declaration path of what the pointer was over when it last moved.
    pub fn hit_route(&self) -> Option<ui_core::Id> {
        self.router
            .hovered()
            .and_then(|node| self.reconciler.node(node))
            .map(|node| node.route)
    }

    pub fn frame_number(&self) -> u64 {
        self.surface.frame()
    }

    pub fn set_blocked(&mut self, blocked: bool) {
        if self.blocked != blocked {
            self.input_pending = true;
            self.caret_blink = None;
        }
        if blocked && !self.blocked {
            self.router.cancel_press(&self.reconciler, self.now);
            self.router.reset_clicks();
            self.editor_click = None;
            self.editor_scrollbar = None;
            self.cancel_pan(self.now);
            self.cancel_editor_selection(self.now);
        }
        self.blocked = blocked;
        self.router.suspend_embedded(&self.reconciler, blocked);
        self.refresh_text_session();
    }

    /// Install the application API's CSS style pass and root environment.
    pub fn set_style_pass(
        &mut self,
        resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
        env: Option<Arc<ui_core::Env>>,
    ) {
        self.style_resolver = resolver;
        self.style_env = env;
        self.reconciler.invalidate_build();
    }

    pub fn set_pointer(&mut self, pointer: Option<Point>) {
        self.pointer = pointer;
    }

    pub fn cursor(&self) -> CursorShape {
        self.cursor.shape_or_default()
    }

    pub fn cursor_icon(&self) -> CursorIcon {
        self.cursor.clone()
    }

    pub(crate) fn ime_state(&self) -> crate::present::ImeState {
        self.ime.clone()
    }

    /// Whether this surface consumes the pointer: a hovered node or a live gesture.
    pub fn pointer_inside(&self) -> bool {
        self.pointer.is_some_and(|point| {
            self.reconciler
                .modal_input_area()
                .is_some_and(|area| area.contains(point))
        }) || self.router.hovered().is_some()
            || self.router.captured().is_some()
            || self.pan.is_some()
            || self.editor_scrollbar.is_some()
    }

    /// Drop every measured size: faces changed, so every node lays out again.
    pub fn invalidate_layout(&mut self) {
        self.reconciler.invalidate_layout();
    }

    pub fn invalidate_geometry(&mut self) {
        self.geometry_pending = true;
        self.engine.open_geometry_demand();
    }

    pub fn invalidate_paint(&mut self) {
        self.scene_pending = true;
    }

    pub(crate) fn invalidate_build(&mut self) {
        self.reconciler.invalidate_build();
    }

    pub(crate) fn invalidate_external_dependencies(&mut self) -> bool {
        self.reconciler.invalidate_external_dependencies()
    }

    /// The cursor `at` should show, hit testing the tree as it stands.
    pub fn cursor_shape_at(&self, at: Point) -> CursorShape {
        self.cursor_icon_at(at).shape_or_default()
    }

    /// The complete cursor request at `at`, including embedded page cursors.
    pub fn cursor_icon_at(&self, at: Point) -> CursorIcon {
        if let Some(owner) = self.router.captured_gesture(&self.reconciler) {
            return CursorIcon::Shape(cursor_for(&self.reconciler, Some(owner)));
        }
        if let Some(cursor) = self.router.embedded_cursor_icon_at(&self.reconciler, at) {
            return cursor;
        }
        if self.editor_scrollbar_at(at).is_some() {
            return CursorIcon::Shape(CursorShape::Arrow);
        }
        let hit = ui_core::input::hit::cursor_hit_test_template(&self.reconciler, at);
        CursorIcon::Shape(cursor_for(&self.reconciler, hit))
    }

    /// The cursor for the pointer's last position, or the ordinary arrow when it is outside.
    fn cursor_at_pointer(&self) -> CursorIcon {
        if self.editor_scrollbar.is_some() {
            return CursorIcon::Shape(CursorShape::Arrow);
        }
        self.pointer
            .map_or(CursorIcon::default(), |at| self.cursor_icon_at(at))
    }

    /// Whether recorded build dependencies or explicit invalidation need work.
    pub fn has_pending_build(&self) -> bool {
        self.reconciler.has_pending_build()
    }

    #[deprecated(note = "use has_pending_update")]
    pub fn is_dirty(&self) -> bool {
        self.has_pending_update()
    }

    /// Whether retained inputs or a declaration, style or geometry phase need work.
    pub fn has_pending_update(&self) -> bool {
        self.reconciler.has_pending_layout()
            || self.reconciler.has_pending_virtual_layout()
            || self.input_pending
            || self.geometry_pending
            || self.reconciler.has_pending_style()
            || self.reconciler.has_scroll_operations()
            || self.routing_changed
            || self.has_pending_build()
            || self
                .editor_versions
                .iter()
                .any(|(editor, version)| editor.version() != *version)
    }

    /// Whether the node model is still travelling.
    pub fn is_animating(&self) -> bool {
        self.animating
            || self.reconciler.indications_need_frame()
            || self.scrolls.values().any(ScrollState::is_animating)
            || self
                .editor_offsets
                .values()
                .any(|viewport| viewport.motion.is_animating())
            || self.editor_selection_velocity() != Point::ZERO
    }

    /// When this lane's next time-based step is due, if one is.
    pub fn next_wake(&self) -> Option<Duration> {
        self.next_wake_at(self.now)
    }

    pub(crate) fn next_wake_at(&self, now: f64) -> Option<Duration> {
        let blink = self
            .caret_blink
            .as_ref()
            .and_then(|blink| blink.deadline)
            .map(|deadline| Duration::from_secs_f64((deadline - now).max(0.0)));
        match (self.animation_wake(), blink) {
            (Some(animation), Some(blink)) => Some(animation.min(blink)),
            (animation, blink) => animation.or(blink),
        }
    }

    fn animation_wake(&self) -> Option<Duration> {
        if !self.is_animating() {
            return None;
        }
        if self.reconciler.has_component_motion(&self.anim, self.now)
            || self.reconciler.indications_need_frame()
            || self.scrolls.values().any(ScrollState::is_animating)
            || self
                .editor_offsets
                .values()
                .any(|viewport| viewport.motion.is_animating())
            || self.editor_selection_velocity() != Point::ZERO
        {
            return Some(Duration::ZERO);
        }
        let now = self.now;
        let next = self
            .anim
            .moving(now)
            .into_iter()
            .filter_map(|motion| {
                let ui_core::reactive::anim::Moving::Tween {
                    progress,
                    duration,
                    delay,
                    ..
                } = motion
                else {
                    return None;
                };
                Some(Duration::from_secs_f64(
                    ((1.0 - progress) * duration + delay).max(0.0) as f64,
                ))
            })
            .min();
        // A travelling paint value reports no deadline of its own; the loop must turn again.
        Some(next.unwrap_or(Duration::ZERO))
    }

    /// Take the copies handlers asked for.
    pub fn take_copies(&mut self) -> Vec<ClipboardCommand> {
        self.output.take_clipboard()
    }

    /// Take the pointer steps a build asked for.
    pub fn take_nudges(&mut self) -> Vec<(f32, f32)> {
        self.output.take_pointer_steps()
    }

    /// Whether a build asked the platform to close this surface; takes the request.
    pub fn take_close(&mut self) -> bool {
        self.output.take_close()
    }

    /// Take an operating-system drag the frame's `drag_out` source asked for.
    pub(crate) fn take_native_drag(&mut self) -> Option<crate::session::NativeDrag> {
        if let Some(drag) = self.native_drag.take() {
            return Some(drag);
        }
        let (data, bounds, origin) = self.router.take_native_drag()?;
        let image = self.router.native_drag_source().and_then(|source| {
            let (list, painted) = self.surface.resolved().subtree_where(|owner| {
                let mut current = Some(owner);
                while let Some(node) = current.and_then(|node| self.reconciler.node(node)) {
                    if node.id == source {
                        return true;
                    }
                    current = node.parent;
                }
                false
            });
            self.surface.drag_image(&list, painted, origin, self.scale)
        });
        Some(crate::session::NativeDrag {
            data,
            bounds,
            origin,
            image,
        })
    }

    pub(crate) fn take_host_output(&mut self) -> HostOutput {
        std::mem::take(&mut self.output)
    }

    /// Route one platform event; returns whether anything took it.
    pub fn handle(&mut self, event: &Event) -> bool {
        self.handle_at(event, self.now)
    }

    pub(crate) fn handle_at(&mut self, event: &Event, now: f64) -> bool {
        self.handle_with_samples(event, now, &[])
    }

    pub(crate) fn pointer_move_boundary(&self, position: Point) -> bool {
        if let Some(pan) = &self.pan {
            return self.has_pending_build()
                || !self.pan_is_live(pan)
                || (!pan.active
                    && (ui_core::input::drag::past_threshold(pan.origin, position)
                        || self.cursor_icon_at(position) != self.cursor
                        || self
                            .router
                            .pointer_move_boundary(&self.reconciler, position)));
        }
        self.editor_selection.is_some()
            || self.editor_scrollbar.is_some()
            || self.has_pending_build()
            || self.cursor_icon_at(position) != self.cursor
            || self
                .router
                .pointer_move_boundary(&self.reconciler, position)
    }

    pub(crate) fn handle_with_samples(
        &mut self,
        event: &Event,
        now: f64,
        samples: &[Point],
    ) -> bool {
        self.refresh_text_session();
        let native_event;
        let event = if let Event::TextInput { session, input } = event {
            if !self.ime.enabled || session.is_none() || self.text_session != *session {
                log::debug!(target: "ui_input_probe", "ignored stale text session {session:?}");
                return false;
            }
            native_event = input.clone().into_event();
            &native_event
        } else {
            event
        };
        let input_kind = match event {
            Event::PointerPressed { .. } => "press",
            Event::PointerMoved { .. } => "move",
            Event::PointerReleased { .. } => "release",
            Event::PointerLeft => "leave",
            Event::PointerCancelled => "cancel",
            Event::Focused(true) => "focus-in",
            Event::Focused(false) => "focus-out",
            Event::Ime(_) => "ime",
            Event::Preedit(_) => "preedit",
            Event::DeleteSurrounding { .. } => "delete-surrounding",
            _ => "other",
        };
        log::debug!(target: "ui_input_probe", "event={input_kind} focused={:?} captured={:?} selection={}", self.router.focused(), self.router.captured(), self.editor_selection.is_some());
        if matches!(event, Event::Focused(_) | Event::PointerCancelled) {
            let before = self.route_key();
            if let Event::Focused(focused) = event {
                let changed = self.native_focused != *focused;
                if changed {
                    self.native_focused = *focused;
                    self.caret_blink = None;
                    self.input_pending = true;
                }
                if !focused {
                    self.pastes.clear();
                    self.embedded_pastes.clear();
                    if let Some(editor) = self
                        .router
                        .focused()
                        .and_then(|node| self.reconciler.editor(node))
                    {
                        self.input_pending |= editor.update(|editor| editor.set_preedit(None));
                    }
                    self.ime_binding = None;
                    self.text_session = None;
                    if changed {
                        self.ime_reset_generation += 1;
                    }
                    self.ime = crate::present::ImeState {
                        reset_generation: self.ime_reset_generation,
                        ..Default::default()
                    };
                }
            }
            if !matches!(event, Event::Focused(true)) {
                self.editor_scrollbar = None;
                self.cancel_pan(now);
                self.cancel_editor_selection(now);
            }
            let ran = self.router.handle(&self.reconciler, event, now);
            self.collect_clipboard_reads();
            self.collect_embedded_host_output();
            self.routing_changed |= before != self.route_key();
            return ran;
        }
        if !self.native_focused
            && matches!(
                event,
                Event::KeyPressed { .. }
                    | Event::KeyRepeated { .. }
                    | Event::KeyReleased { .. }
                    | Event::Text(_)
                    | Event::Ime(_)
                    | Event::Preedit(_)
                    | Event::DeleteSurrounding { .. }
                    | Event::Paste(_)
            )
        {
            return false;
        }
        if let Event::ClipboardRead { request, result } = event {
            if let Some(operation) = self.clipboard_reads.remove(request) {
                operation.complete(result.clone());
                return true;
            }
            if let Some(target) = self.embedded_pastes.remove(request) {
                if let Ok(Some(text)) = result
                    && !text.is_empty()
                    && !self.blocked
                    && self.router.focused_embedded_target().as_ref() == Some(&target)
                {
                    target.0.paste(text.clone());
                }
                return true;
            }
            let Some(stamp) = self.pastes.remove(request) else {
                return false;
            };
            let text = match result {
                Ok(Some(text)) if !text.is_empty() => text,
                Ok(Some(_)) | Ok(None) => return true,
                Err(error) => {
                    log::warn!("ui-platform: clipboard text read failed: {error:?}");
                    return true;
                }
            };
            if self.blocked {
                return true;
            }
            if let Some(editor) = self.reconciler.editor(stamp.node)
                && self.reconciler.input_allows(stamp.node)
                && !editor.read_only()
                && editor.stamp(stamp.node) == stamp
            {
                let range = editor.with(|editor| editor.value().selection.range());
                let outcome = editor.replace(range, text, None);
                self.input_pending |= outcome.changed;
            }
            return true;
        }
        if self.blocked {
            return false;
        }
        if let Event::Dnd(dnd) = event {
            match dnd {
                ui_core::DndEvent::Entered { pos, .. }
                | ui_core::DndEvent::Over { pos }
                | ui_core::DndEvent::Dropped { pos, .. } => {
                    self.pointer = Some(*pos);
                    self.drag_pointer = Some(*pos);
                }
                ui_core::DndEvent::Left | ui_core::DndEvent::Finished { .. } => {
                    self.drag_pointer = None;
                }
            }
        }
        self.validate_editor_selection(now);
        let escape = matches!(
            event,
            Event::KeyPressed {
                key: ui_core::Key::Escape
            } | Event::KeyRepeated {
                key: ui_core::Key::Escape
            }
        );
        let composition = escape
            && self
                .router
                .focused()
                .and_then(|node| self.reconciler.editor(node))
                .and_then(|editor| {
                    editor.command_for_key(ui_core::Key::Escape, self.router.modifiers())
                })
                == Some(EditorCommand::Composition);
        if escape && !composition && self.editor_scrollbar.take().is_some() {
            self.routing_changed = true;
            return true;
        }
        if !escape
            && matches!(
                event,
                Event::KeyPressed { .. } | Event::KeyRepeated { .. } | Event::Text(_)
            )
        {
            self.editor_scrollbar = None;
        }
        if self.handle_editor_scrollbar(event, now) {
            self.update_cursor();
            return true;
        }
        if !escape
            && matches!(
                event,
                Event::KeyPressed { .. }
                    | Event::KeyRepeated { .. }
                    | Event::Text(_)
                    | Event::PointerPressed {
                        button: ui_core::PointerButton::Primary,
                        ..
                    }
            )
        {
            self.cancel_editor_selection(now);
        }
        if !composition && self.handle_pan(event, now, samples) {
            return true;
        }
        // A wheel is the engine's when it lands inside a `SCROLL_OWNED` container: the
        // router has no scroll semantics, so the offset is accumulated here and applied
        // before the next layout.
        if let Event::Scroll { pos, delta, input } = event {
            if self
                .router
                .handle_with_samples(&self.reconciler, event, now, samples)
            {
                self.collect_embedded_host_output();
                return true;
            }
            if *delta != Point::ZERO {
                self.cancel_pan(now);
            }
            let horizontal = matches!(input.phase_x, ScrollPhase::Ended | ScrollPhase::Momentum);
            let vertical = matches!(input.phase_y, ScrollPhase::Ended | ScrollPhase::Momentum);
            if horizontal || vertical {
                for state in self.scrolls.values_mut() {
                    state.release_feedback(horizontal, vertical, now);
                }
                for viewport in self.editor_offsets.values_mut() {
                    viewport.motion.release_feedback(horizontal, vertical, now);
                }
            }
            if *delta == Point::ZERO {
                return false;
            }
            let pos = self.drag_pointer.unwrap_or(*pos);
            let moved = self.wheel_chain(pos, *delta, *input, now);
            if moved {
                self.geometry_pending = true;
            }
            return moved;
        }
        let before = self.route_key();
        let ran = self
            .router
            .handle_with_samples(&self.reconciler, event, now, samples);
        if !ran && self.keyboard_scroll(event, now) {
            self.collect_clipboard_reads();
            self.collect_embedded_host_output();
            self.routing_changed |= before != self.route_key();
            self.update_cursor();
            return true;
        }
        if let Event::Dnd(dnd) = event {
            match dnd {
                ui_core::DndEvent::Finished { outcome } => {
                    if let Some(outcome) = outcome {
                        if let Some((_, effect)) = self.drag_finished.as_mut() {
                            *effect = Some(outcome.action);
                        }
                    } else {
                        self.drag_finished = None;
                    }
                }
                ui_core::DndEvent::Entered { .. }
                | ui_core::DndEvent::Over { .. }
                | ui_core::DndEvent::Left
                | ui_core::DndEvent::Dropped { .. } => {
                    self.route_embedded_dnd(dnd);
                }
            }
        }
        if escape && !composition && self.router.selecting().is_none() {
            self.cancel_editor_selection(now);
        }
        self.collect_clipboard_reads();
        self.collect_embedded_host_output();
        let shortcut = matches!(event, Event::KeyPressed { .. } | Event::KeyRepeated { .. })
            && self.router.command_result() != ui_core::CommandResult::Continue;
        let command = self.router.editor_command();
        let editor = self
            .router
            .focused()
            .and_then(|node| self.reconciler.editor(node));
        self.validate_editor_selection(now);
        let mut edited = self.editor_pointer(event, now);
        if let Some(editor) = editor {
            if !edited
                && let Some((owner, command)) = command
                && Some(owner) == self.router.focused()
            {
                edited = self.editor_clipboard(command, &editor)
                    || self.editor_navigation(command, &editor);
                if !edited && let Some(outcome) = editor.execute(command) {
                    self.input_pending |= outcome.changed;
                    if outcome.changed {
                        self.cancel_editor_selection(now);
                    }
                }
                edited = true;
            } else if !shortcut
                && !edited
                && !matches!(event, Event::KeyPressed { .. } | Event::KeyRepeated { .. })
                && let Some(outcome) = editor.handle(event, self.router.modifiers())
            {
                self.input_pending |= outcome.changed;
                if outcome.changed {
                    self.cancel_editor_selection(now);
                }
                edited = true;
            }
            if !matches!(
                command,
                Some((
                    _,
                    EditorCommand::Move {
                        movement: TextMovement::Line { .. } | TextMovement::Page { .. },
                        ..
                    }
                ))
            ) && matches!(
                event,
                Event::KeyPressed { .. }
                    | Event::KeyRepeated { .. }
                    | Event::Text(_)
                    | Event::Ime(_)
                    | Event::Preedit(_)
                    | Event::PointerPressed { .. }
            ) && let Some(node) = self.router.focused()
                && let Some(viewport) = self.editor_offsets.get_mut(&node)
            {
                viewport.vertical = None;
            }
        }
        if edited
            && matches!(command, Some((_, EditorCommand::Move { .. })))
            && let Some(viewport) = self
                .router
                .focused()
                .and_then(|node| self.editor_offsets.get_mut(&node))
        {
            viewport.reveal_requested = true;
            self.geometry_pending = true;
        }
        if let Event::PointerMoved { pos } = event {
            self.pointer = Some(*pos);
        }
        if matches!(event, Event::PointerLeft) {
            self.pointer = None;
        }
        // Hover, press, focus, capture and drag are build inputs even when no handler
        // ran: a reader or selector may depend on them. Damage is still diffed later.
        self.routing_changed |= before != self.route_key();
        self.update_cursor();
        ran || edited
    }

    fn collect_clipboard_reads(&mut self) {
        for operation in self.reconciler.take_clipboard_reads() {
            let request = operation.request;
            self.clipboard_reads.insert(request, operation);
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::ReadText { request },
                ));
        }
        for content in self.reconciler.take_clipboard_writes() {
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::Copy {
                        content,
                        kind: crate::clipboard::ClipboardKind::Selection,
                    },
                ));
        }
    }

    fn route_embedded_dnd(&mut self, event: &ui_core::DndEvent) {
        use ui_core::input::embedded::{EmbeddedDragEvent, EmbeddedDragPhase};
        let point = match event {
            ui_core::DndEvent::Entered { pos, .. }
            | ui_core::DndEvent::Over { pos }
            | ui_core::DndEvent::Dropped { pos, .. } => Some(*pos),
            ui_core::DndEvent::Left => self.pointer,
            ui_core::DndEvent::Finished { .. } => None,
        };
        let Some(point) = point else {
            return;
        };
        let Some((target, viewport)) = self.router.embedded_viewport_at(&self.reconciler, point)
        else {
            return;
        };
        let local = Point::new(point.x - viewport.origin.x, point.y - viewport.origin.y);
        let effect = ui_core::negotiate_effect(
            ui_core::DropEffects::ALL,
            ui_core::DropEffect::Copy,
            self.router.modifiers(),
        )
        .unwrap_or_default();
        let empty = Vec::new();
        let (phase, types, data) = match event {
            ui_core::DndEvent::Entered { types, .. } => (EmbeddedDragPhase::Entered, types, None),
            ui_core::DndEvent::Over { .. } => (EmbeddedDragPhase::Updated, &empty, None),
            ui_core::DndEvent::Left => (EmbeddedDragPhase::Left, &empty, None),
            ui_core::DndEvent::Dropped { data, .. } => {
                (EmbeddedDragPhase::Dropped, &empty, Some(data))
            }
            ui_core::DndEvent::Finished { .. } => return,
        };
        if target.0.drag(EmbeddedDragEvent {
            phase,
            local,
            types,
            data,
            effect,
        }) {
            self.input_pending = true;
            self.routing_changed = true;
        }
    }

    fn collect_embedded_host_output(&mut self) {
        for content in self.reconciler.take_embedded_clipboard_writes() {
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::Copy {
                        content,
                        kind: crate::clipboard::ClipboardKind::Selection,
                    },
                ));
        }
        let Some(target) = self.router.focused_embedded_target() else {
            return;
        };
        if target.0.take_paste_request() {
            let request = crate::clipboard::ClipboardRequestId::new();
            self.embedded_pastes.insert(request, target.clone());
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::ReadText { request },
                ));
        }
        if let Some(drag) = target.0.take_drag_request() {
            let request = drag.request;
            let viewport = self.router.embedded_viewport(&self.reconciler, &target);
            let origin = viewport.map_or(drag.origin, |rect| {
                Point::new(rect.origin.x + drag.origin.x, rect.origin.y + drag.origin.y)
            });
            let image = drag.image.map(|image| {
                let width = image.width;
                let height = image.height;
                let hotspot = (image.hotspot_x as i32, image.hotspot_y as i32);
                crate::session::DragImage::from_pixels(
                    (width, height),
                    straight_rgba_to_bgra(&image.rgba),
                    hotspot,
                    image.scale,
                )
            });
            self.native_drag = Some(crate::session::NativeDrag {
                data: drag.data,
                bounds: viewport,
                origin,
                image,
            });
            self.drag_finished = Some((request, None));
        }
        if let Some((request, effect)) = self.drag_finished.take() {
            target.0.drag_finished(request, effect);
            self.input_pending = true;
        }
    }

    fn cancel_editor_selection(&mut self, now: f64) {
        if self.editor_selection.is_some() || self.router.selecting().is_some() {
            log::debug!(target: "ui_input_probe", "selection cancelled: captured={:?}", self.router.captured());
        }
        if self.editor_selection.take().is_some() {
            self.editor_click = None;
            self.router.reset_clicks();
        }
        if self.router.selecting().is_some() {
            self.router.cancel_selection(&self.reconciler, now);
            self.routing_changed = true;
        }
    }

    fn validate_editor_selection(&mut self, now: f64) {
        if self.editor_click.as_ref().is_some_and(|stamp| {
            self.reconciler
                .editor(stamp.node)
                .is_none_or(|editor| editor.stamp(stamp.node) != *stamp)
        }) {
            self.editor_click = None;
            self.router.reset_clicks();
        }
        if self
            .editor_click
            .as_ref()
            .is_some_and(|stamp| self.router.focused() != Some(stamp.node))
        {
            self.editor_click = None;
        }
        if self.editor_selection.as_ref().is_some_and(|selection| {
            self.router.focused() != Some(selection.stamp.node)
                || self
                    .reconciler
                    .editor(selection.stamp.node)
                    .is_none_or(|editor| editor.stamp(selection.stamp.node) != selection.stamp)
        }) {
            self.cancel_editor_selection(now);
        }
    }

    fn editor_pointer(&mut self, event: &Event, now: f64) -> bool {
        let (pos, pressed, released) = match event {
            Event::PointerPressed {
                pos,
                button: ui_core::PointerButton::Primary,
            } => (*pos, true, false),
            Event::PointerMoved { pos } => (*pos, false, false),
            Event::PointerReleased {
                pos,
                button: ui_core::PointerButton::Primary,
            } => (*pos, false, true),
            _ => return false,
        };
        if pressed {
            self.editor_selection = None;
        } else if self.advance_editor_selection(now, self.scale) {
            self.input_pending = true;
        }
        let node = if pressed {
            self.router.selecting()
        } else {
            self.editor_selection
                .as_ref()
                .map(|selection| selection.stamp.node)
        };
        let Some(node) = node else { return false };
        let Some(editor) = self.reconciler.editor(node) else {
            self.cancel_editor_selection(now);
            return false;
        };
        if !pos.x.is_finite() || !pos.y.is_finite() {
            if released {
                self.cancel_editor_selection(now);
            }
            return false;
        }
        let Some(position) = self.editor_pointer_position(node, pos, self.scale) else {
            self.cancel_editor_selection(now);
            return false;
        };
        let base = if let Some(selection) = &self.editor_selection {
            selection.base
        } else if self.router.modifiers().shift {
            SelectionBase {
                range: ui_core::TextSelection::collapsed(
                    editor.with(|editor| editor.value().selection.anchor),
                ),
                granularity: SelectionGranularity::Grapheme,
            }
        } else {
            let granularity = match self.router.press_clicks() {
                2.. if editor.sensitive() => SelectionGranularity::Paragraph,
                2 => SelectionGranularity::Word,
                3.. => SelectionGranularity::Paragraph,
                _ => SelectionGranularity::Grapheme,
            };
            SelectionBase {
                range: editor.with(|model| {
                    SelectionBase::unit(
                        &model.value().text,
                        position,
                        granularity,
                        editor.multiline() && !editor.sensitive(),
                    )
                }),
                granularity,
            }
        };
        self.input_pending |= editor.update(|model| {
            model.set_selection(base.extend(
                &model.value().text,
                position,
                editor.multiline() && !editor.sensitive(),
            ))
        });
        self.editor_click = Some(editor.stamp(node));
        if let Some(viewport) = self.editor_offsets.get_mut(&node) {
            viewport.vertical = None;
        }
        self.editor_selection = (!released).then(|| EditorSelection {
            stamp: editor.stamp(node),
            base,
            pointer: pos,
            sampled: now,
        });
        log::debug!(target: "ui_input_probe", "selection pointer: pressed={pressed} released={released} node={node:?} caret={} captured={:?}", position.offset, self.router.captured());
        true
    }

    fn editor_pointer_geometry(&self, node: NodeId, pointer: Point) -> Option<(Point, Point)> {
        let geometry = self.editor_geometry.get(&node)?;
        let view = LayoutStore::geometry(&self.reconciler, node)?;
        let bounds = self.reconciler.node(node)?.visual_rect();
        let content = Rect::new(
            bounds.min_x() + view.used_inset.left,
            bounds.min_y() + view.used_inset.top,
            (bounds.size.w - view.used_inset.left - view.used_inset.right).max(0.0),
            (bounds.size.h - view.used_inset.top - view.used_inset.bottom).max(0.0),
        );
        let inverse = geometry.transform.inverse()?;
        let clip = geometry.clip;
        if clip.is_empty() || content.is_empty() {
            return None;
        }
        let visible = Point::new(
            pointer.x.clamp(clip.min_x(), clip.max_x()),
            pointer.y.clamp(clip.min_y(), clip.max_y()),
        );
        let visible = inverse.apply_point(visible);
        let visible = Point::new(
            visible.x.clamp(content.min_x(), content.max_x()),
            visible.y.clamp(content.min_y(), content.max_y()),
        );
        Some((inverse.apply_point(pointer), visible))
    }

    fn editor_pointer_position(
        &self,
        node: NodeId,
        pointer: Point,
        scale: f32,
    ) -> Option<ui_core::TextPosition> {
        let (_, visible) = self.editor_pointer_geometry(node, pointer)?;
        let editor = self.reconciler.editor(node)?;
        let text = self.current_editor_text(node, &editor)?;
        Some(
            editor.committed_display().to_source(
                self.surface
                    .text()
                    .borrow_mut()
                    .position_at(&text, visible, scale),
            ),
        )
    }

    fn editor_selection_velocity(&self) -> Point {
        let Some(selection) = &self.editor_selection else {
            return Point::ZERO;
        };
        let node = selection.stamp.node;
        let Some(viewport) = self.editor_offsets.get(&node) else {
            return Point::ZERO;
        };
        if self.blocked
            || !self.native_focused
            || self.router.selecting() != Some(node)
            || self.router.focused() != Some(node)
            || self
                .reconciler
                .editor(node)
                .is_none_or(|editor| editor.stamp(node) != selection.stamp)
        {
            return Point::ZERO;
        }
        let Some((pointer, visible)) = self.editor_pointer_geometry(node, selection.pointer) else {
            return Point::ZERO;
        };
        let speed = |distance: f32, offset: f32, minimum: f32, maximum: f32| {
            if (distance < 0.0 && offset > minimum) || (distance > 0.0 && offset < maximum) {
                distance.clamp(-20.0, 20.0) * 20.0
            } else {
                0.0
            }
        };
        Point::new(
            speed(
                pointer.x - visible.x,
                viewport.offset().x,
                viewport.minimum.x,
                viewport.maximum.x,
            ),
            speed(
                pointer.y - visible.y,
                viewport.offset().y,
                viewport.minimum.y,
                viewport.maximum.y,
            ),
        )
    }

    fn advance_editor_selection(&mut self, now: f64, scale: f32) -> bool {
        let velocity = self.editor_selection_velocity();
        let Some(selection) = &mut self.editor_selection else {
            return false;
        };
        let elapsed = (now - selection.sampled).max(0.0);
        selection.sampled = selection.sampled.max(now);
        if velocity == Point::ZERO || elapsed == 0.0 {
            return false;
        }
        let node = selection.stamp.node;
        let base = selection.base;
        let pointer = selection.pointer;
        let Some(viewport) = self.editor_offsets.get_mut(&node) else {
            return false;
        };
        let before = viewport.offset();
        let offset = Point::new(
            (f64::from(before.x) + f64::from(velocity.x) * elapsed)
                .clamp(f64::from(viewport.minimum.x), f64::from(viewport.maximum.x))
                as f32,
            (f64::from(before.y) + f64::from(velocity.y) * elapsed)
                .clamp(f64::from(viewport.minimum.y), f64::from(viewport.maximum.y))
                as f32,
        );
        let consumed = offset - before;
        if consumed == Point::ZERO {
            return false;
        }
        viewport.jump(offset);
        viewport.vertical = None;
        if let Some(geometry) = self.editor_geometry.get_mut(&node) {
            geometry.text.origin = geometry.text.origin - consumed;
        }
        if let Some(position) = self.editor_pointer_position(node, pointer, scale)
            && let Some(editor) = self.reconciler.editor(node)
        {
            editor.update(|model| {
                model.set_selection(base.extend(
                    &model.value().text,
                    position,
                    editor.multiline() && !editor.sensitive(),
                ))
            });
            self.editor_click = Some(editor.stamp(node));
            if let Some(selection) = &mut self.editor_selection {
                selection.stamp = editor.stamp(node);
            }
        }
        true
    }

    fn current_editor_text(
        &self,
        node: NodeId,
        editor: &ui_core::input::edit::Editor,
    ) -> Option<ui_core::text::TextGeometry> {
        let mut text = self.editor_geometry.get(&node)?.text.clone();
        let displayed = text.block.flatten().0;
        let projection = editor.committed_display();
        if displayed != projection.text() {
            let block = Arc::make_mut(&mut text.block);
            let style = block
                .runs
                .first()
                .map(|run| run.style.clone())
                .or_else(|| block.base_style.clone())
                .unwrap_or_default();
            block.runs = vec![ui_core::TextRun::new(projection.text(), style)];
            text.layout = None;
        }
        if text.layout.is_none() {
            let width = LayoutStore::view(&self.reconciler, node)
                .and_then(|view| view.content.and_then(|content| content.wrap_width()))
                .map_or(text.max_width, |width| match width {
                    ui_core::content::WrapWidth::Exact(width) => width,
                    ui_core::content::WrapWidth::UsedMinusPadding => f32::INFINITY,
                });
            text.layout = Some(self.surface.text().borrow_mut().layout(&text.block, width));
        }
        Some(text)
    }

    fn editor_navigation(
        &mut self,
        command: EditorCommand,
        editor: &ui_core::input::edit::Editor,
    ) -> bool {
        let EditorCommand::Move { movement, extend } = command else {
            return false;
        };
        let Some(node) = self.router.focused() else {
            return false;
        };
        let horizontal_key = matches!(
            movement,
            TextMovement::Character { .. } | TextMovement::Word { .. }
        );
        let vertical = matches!(movement, TextMovement::Line { .. });
        let page = matches!(movement, TextMovement::Page { .. });
        let edge = matches!(
            movement,
            TextMovement::LineEdge { .. } | TextMovement::DocumentEdge { .. }
        );
        if !editor.multiline() && !horizontal_key {
            return false;
        }
        let Some(text) = self.current_editor_text(node, editor) else {
            return false;
        };
        let projection = editor.committed_display();
        let selection = projection.selection(editor.with(|editor| editor.value().selection));
        let version = editor.version();
        let mut pass = self.surface.text().borrow_mut();
        let Some(rect) = pass.caret_rect(&text, selection.position(), self.scale) else {
            return false;
        };
        let viewport = self
            .editor_offsets
            .entry(node)
            .or_insert_with(|| EditorViewport {
                editor: editor.clone(),
                motion: ScrollState::default(),
                vertical: None,
                minimum: Point::ZERO,
                maximum: Point::ZERO,
                version: editor.version(),
                configuration: editor.configuration(),
                focused: false,
                reveal: false,
                reveal_requested: false,
                size: Size::ZERO,
                content_size: Size::ZERO,
            });
        let horizontal = viewport
            .vertical
            .filter(|(previous, _)| *previous == version && viewport.editor.same_binding(editor))
            .map_or(rect.center().x - text.origin.x, |(_, horizontal)| {
                horizontal
            });
        let forward = match movement {
            TextMovement::Character { forward }
            | TextMovement::Word { forward }
            | TextMovement::Line { forward }
            | TextMovement::Page { forward } => forward,
            TextMovement::LineEdge { end } | TextMovement::DocumentEdge { end } => end,
        };
        let delta = if forward { 1 } else { -1 };
        let position = if horizontal_key {
            viewport.vertical = None;
            let position = if !extend && !selection.is_collapsed() {
                pass.selection_edge(&text, selection, delta > 0, self.scale)
            } else if matches!(movement, TextMovement::Word { .. }) && editor.sensitive() {
                Some(if delta < 0 {
                    0.into()
                } else {
                    projection.text().len().into()
                })
            } else if matches!(movement, TextMovement::Word { .. }) {
                pass.position_word(&text, selection.position(), delta > 0, self.scale)
            } else {
                pass.position_adjacent(&text, selection.position(), delta > 0, self.scale)
            };
            position.unwrap_or(selection.position())
        } else if edge {
            viewport.vertical = None;
            let end = forward;
            if matches!(movement, TextMovement::DocumentEdge { .. }) {
                ui_core::TextPosition::from(if end { projection.text().len() } else { 0 })
            } else {
                let Some(position) = pass.line_edge(&text, selection.position(), end) else {
                    return false;
                };
                position
            }
        } else {
            let position = if page {
                pass.position_offset(
                    &text,
                    selection.position(),
                    viewport.size.h * delta as f32,
                    text.origin.x + horizontal,
                    self.scale,
                )
            } else {
                pass.position_step(
                    &text,
                    selection.position(),
                    delta,
                    text.origin.x + horizontal,
                    self.scale,
                )
            };
            position.unwrap_or_else(|| {
                if delta < 0 {
                    0.into()
                } else {
                    projection.text().len().into()
                }
            })
        };
        drop(pass);
        let position = projection.to_source(position);
        let anchor = if extend {
            projection.to_source(selection.anchor)
        } else {
            position
        };
        self.input_pending |= editor
            .update(|editor| editor.set_selection(ui_core::TextSelection::new(anchor, position)));
        if vertical || page {
            viewport.vertical = Some((editor.version(), horizontal));
        }
        true
    }

    fn editor_clipboard(
        &mut self,
        command: EditorCommand,
        editor: &ui_core::input::edit::Editor,
    ) -> bool {
        if !matches!(
            command,
            EditorCommand::Copy | EditorCommand::Cut | EditorCommand::Paste
        ) {
            return false;
        }
        if editor.with(|editor| editor.preedit().is_some()) {
            return true;
        }
        let paste = command == EditorCommand::Paste;
        if paste {
            let Some(node) = self.router.focused() else {
                return false;
            };
            let request = crate::clipboard::ClipboardRequestId::new();
            self.pastes.insert(request, editor.stamp(node));
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::ReadText { request },
                ));
            return true;
        }
        let cut = command == EditorCommand::Cut;
        if editor.sensitive() {
            return true;
        }
        let selected = editor.with(|editor| {
            if editor.preedit().is_some() {
                return None;
            }
            let value = editor.value();
            let range = value.selection.range();
            Some((value.text.get(range.clone())?.to_owned(), range))
        });
        let Some((text, range)) = selected else {
            return false;
        };
        if !range.is_empty() {
            self.output
                .push(crate::host_output::HostOperation::Clipboard(
                    ClipboardCommand::Copy {
                        content: crate::clipboard::ClipboardContent::Text(text),
                        kind: crate::clipboard::ClipboardKind::Selection,
                    },
                ));
            if cut {
                self.input_pending |= editor.replace(range, "", None).changed;
            }
        }
        true
    }

    fn update_cursor(&mut self) {
        let cursor = self.cursor_at_pointer();
        if self.cursor != cursor {
            self.cursor = cursor.clone();
            self.output.set_cursor(cursor);
        }
    }

    fn pan_target(&self, pos: Point, button: ui_core::PointerButton) -> Option<NodeId> {
        let mut current = ui_core::input::hit::hit_test_template(&self.reconciler, pos);
        let mut target = None;
        while let Some(id) = current {
            let node = self.reconciler.node(id)?;
            let editor = self.reconciler.editor(id).is_some();
            if (editor && button == ui_core::PointerButton::Primary)
                || (!editor && node.sense().any(Sense::DRAG | Sense::SELECT))
            {
                return None;
            }
            if node.sense().contains(Sense::SCROLL) && !self.owns_scroll(id) {
                break;
            }
            if self.owns_scroll(id) {
                if !crate::scroll::pan_buttons(node, self.style_env.as_deref()).contains(button) {
                    break;
                }
                if target.is_none()
                    && self
                        .scroll_range(id)
                        .is_some_and(|(clip, _, _)| clip.scrolls())
                {
                    target = Some(id);
                }
            }
            current = self.reconciler.visual_parent(id);
        }
        target
    }

    fn pan_is_live(&self, pan: &ScrollPan) -> bool {
        self.reconciler.node(pan.target).is_some_and(|node| {
            !node.held
                && self.reconciler.input_allows(pan.target)
                && self.owns_scroll(pan.target)
                && self
                    .scroll_range(pan.target)
                    .is_some_and(|(clip, _, _)| clip.scrolls())
                && crate::scroll::pan_buttons(node, self.style_env.as_deref()).contains(pan.button)
        })
    }

    fn cancel_pan(&mut self, now: f64) {
        if let Some(pan) = self.pan.take() {
            if pan.button == ui_core::PointerButton::Primary {
                self.router.cancel_press(&self.reconciler, now);
                self.routing_changed = true;
            }
            let mut current = Some(pan.target);
            while let Some(id) = current {
                if self.reconciler.node(id).is_none() {
                    break;
                }
                current = self.reconciler.visual_parent(id);
                if self.scroll_state(id).is_some()
                    && let Some(state) = self.scroll_state_mut(id)
                {
                    state.release_feedback(true, true, now);
                }
            }
        }
    }

    fn handle_pan(&mut self, event: &Event, now: f64, samples: &[Point]) -> bool {
        if self.pan.as_ref().is_some_and(|pan| !self.pan_is_live(pan)) {
            self.cancel_pan(now);
        }
        if let Event::PointerPressed { pos, button } = event {
            self.cancel_pan(now);
            if self.router.embedded_pointer_at(&self.reconciler, *pos) {
                return false;
            }
            let mut current = ui_core::input::hit::hit_test_template(&self.reconciler, *pos);
            while let Some(id) = current {
                let Some(node) = self.reconciler.node(id) else {
                    break;
                };
                current = self.reconciler.visual_parent(id);
                let preference = crate::scroll::motion_preference(
                    node,
                    self.style_env.as_deref(),
                    self.anim.motion(),
                );
                self.collection_alignments.remove(&id);
                if self.scroll_state(id).is_some()
                    && let Some(state) = self.scroll_state_mut(id)
                {
                    self.geometry_pending |= state.interrupt(now, preference);
                }
            }
            self.pan = self.pan_target(*pos, *button).map(|target| ScrollPan {
                target,
                button: *button,
                origin: *pos,
                last: *pos,
                active: false,
                last_time: now,
            });
            return false;
        }
        if matches!(
            event,
            Event::KeyPressed {
                key: ui_core::Key::Escape
            } | Event::KeyRepeated {
                key: ui_core::Key::Escape
            }
        ) && self.pan.is_some()
        {
            self.cancel_pan(now);
            return true;
        }
        let Some(mut pan) = self.pan.take() else {
            return false;
        };
        let position = match event {
            Event::PointerMoved { pos } => Some((*pos, false)),
            Event::PointerReleased { pos, button } if *button == pan.button => Some((*pos, true)),
            _ => None,
        };
        let Some((pos, released)) = position else {
            self.pan = Some(pan);
            return false;
        };
        if !pos.x.is_finite() || !pos.y.is_finite() {
            self.pan = Some(pan);
            return false;
        }
        if !pan.active && ui_core::input::drag::past_threshold(pan.origin, pos) {
            pan.active = true;
            self.router.cancel_press(&self.reconciler, now);
            self.routing_changed = true;
        }
        let active = pan.active;
        if active {
            let mut previous = Vec::new();
            let mut current = Some(pan.target);
            while let Some(id) = current {
                if self.owns_scroll(id)
                    && let Some(state) = self.scroll_state_mut(id)
                {
                    previous.push((id, state.offset));
                }
                current = self.reconciler.visual_parent(id);
            }
            for position in samples.iter().copied().chain(std::iter::once(pos)) {
                if !position.x.is_finite() || !position.y.is_finite() || position == pan.last {
                    continue;
                }
                self.geometry_pending |= self.scroll_chain(
                    pan.target,
                    Point::new(pan.last.x - position.x, pan.last.y - position.y),
                    ScrollGesture::Pan { button: pan.button },
                    now,
                );
                pan.last = position;
            }
            for (id, offset) in previous {
                if let Some(state) = self.scroll_state_mut(id) {
                    state.sample_pan(offset, now - pan.last_time, now);
                }
            }
            self.pointer = Some(pos);
            pan.last_time = now;
            self.update_cursor();
        }
        self.pan = Some(pan);
        if released {
            if active {
                let mut current = self.pan.as_ref().map(|pan| pan.target);
                while let Some(id) = current {
                    let Some(node) = self.reconciler.node(id) else {
                        break;
                    };
                    current = self.reconciler.visual_parent(id);
                    let preference = crate::scroll::motion_preference(
                        node,
                        self.style_env.as_deref(),
                        self.anim.motion(),
                    );
                    let enabled = crate::scroll::kinetic_scrolling(node, self.style_env.as_deref());
                    if let Some(state) = self.scroll_state_mut(id) {
                        state.release_pan(now, enabled, preference);
                    }
                }
                self.cancel_pan(now);
            } else {
                self.pan = None;
            }
        }
        active
    }

    /// The engine-owned scroller a wheel at `pos` starts from.
    fn wheel_start(&self, pos: Point) -> Option<NodeId> {
        let mut current = ui_core::input::hit::hit_test_template(&self.reconciler, pos);
        while let Some(id) = current {
            let Some(node) = self.reconciler.node(id) else {
                break;
            };
            let sense = node.sense();
            if self.owns_scroll(id) {
                return Some(id);
            }
            // An app-owned scroller takes the gesture itself; the engine must not move
            // what sits behind it.
            if sense.contains(Sense::SCROLL) {
                return None;
            }
            current = self.reconciler.visual_parent(id);
        }
        None
    }

    fn owns_scroll(&self, id: NodeId) -> bool {
        let Some(node) = self.reconciler.node(id) else {
            return false;
        };
        let sense = node.sense();
        if sense.contains(Sense::SCROLL) && !sense.contains(Sense::SCROLL_OWNED) {
            return false;
        }
        if self.reconciler.editor(id).is_some() {
            return self.editor_offsets.contains_key(&id);
        }
        LayoutStore::geometry(&self.reconciler, id)
            .is_some_and(|view| view.clip.is_scroll_container())
    }

    /// What a stored offset may be for `id`: the axes it scrolls, its content extent and
    /// the viewport the content travels through.
    fn scroll_range(&self, id: NodeId) -> Option<(Clip, Size, Size)> {
        if let Some(viewport) = self.editor_offsets.get(&id) {
            return Some((
                Clip {
                    x: if viewport.content_size.w > viewport.size.w {
                        Overflow::Scroll
                    } else {
                        Overflow::Hidden
                    },
                    y: Overflow::Scroll,
                },
                Size::new(
                    viewport.size.w + viewport.maximum.x - viewport.minimum.x,
                    viewport.size.h + viewport.maximum.y - viewport.minimum.y,
                ),
                viewport.size,
            ));
        }
        let view = LayoutStore::geometry(&self.reconciler, id)?;
        let pad = view.used_inset;
        Some((
            view.clip,
            view.scroll_extent.unwrap_or(Size::ZERO),
            Size::new(
                (view.rect.size.w - pad.left - pad.right).max(0.0),
                (view.rect.size.h - pad.top - pad.bottom).max(0.0),
            ),
        ))
    }

    fn scroll_state(&self, id: NodeId) -> Option<&ScrollState> {
        if let Some(viewport) = self.editor_offsets.get(&id) {
            Some(&viewport.motion)
        } else {
            self.reconciler
                .node(id)
                .and_then(|node| self.scrolls.get(&Self::scroll_key(node)))
        }
    }

    fn scroll_state_mut(&mut self, id: NodeId) -> Option<&mut ScrollState> {
        if let Some(viewport) = self.editor_offsets.get_mut(&id) {
            Some(&mut viewport.motion)
        } else {
            let key = Self::scroll_key(self.reconciler.node(id)?);
            Some(self.scrolls.entry(key).or_default())
        }
    }

    /// Accumulate a wheel step into one engine-owned scroller, returning the part of the
    /// step the container could not take.
    fn scroll_owned_delta(
        &mut self,
        id: NodeId,
        delta: Point,
        map_vertical: bool,
        smooth: bool,
        now: f64,
    ) -> Option<Point> {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return None;
        }
        if !self.owns_scroll(id) {
            return None;
        }
        let node = self.reconciler.node(id)?;
        let route = Self::scroll_key(node);
        let preference =
            crate::scroll::motion_preference(node, self.style_env.as_deref(), self.anim.motion());
        let (clip, extent, viewport) = self.scroll_range(id)?;
        if !clip.scrolls() {
            return None;
        }
        if delta != Point::ZERO {
            self.collection_alignments.remove(&id);
        }
        let state = self.scroll_state_mut(id)?;
        let advanced = state.advance(now, preference);
        let current = if smooth {
            state.wheel_target()
        } else {
            state.offset
        };
        let mut next = current;
        let scrolls_x = clip.x == Overflow::Scroll;
        let scrolls_y = clip.y == Overflow::Scroll;
        let overflow_x = (extent.w - viewport.w).max(0.0);
        let overflow_y = (extent.h - viewport.h).max(0.0);
        let available = state.unwind_feedback(
            ui_core::input::scroll::ScrollOffset {
                x: delta.x,
                y: delta.y,
            },
            map_vertical && scrolls_x && !scrolls_y && delta.x == 0.0,
            now,
        );
        let mut rest = Point::new(available.x, available.y);
        if map_vertical && scrolls_x && !scrolls_y {
            // A strip that scrolls only sideways takes the upright wheel: a mouse has one
            // wheel, and a modifier should not be needed to reach it.
            if delta.x != 0.0 {
                next.x = (current.x + available.x).clamp(0.0, overflow_x);
                rest.x -= next.x - current.x;
            } else if delta.y != 0.0 {
                next.x = (current.x + available.y).clamp(0.0, overflow_x);
                rest.y -= next.x - current.x;
            }
        } else {
            if scrolls_x && delta.x != 0.0 {
                next.x = (current.x + available.x).clamp(0.0, overflow_x);
                rest.x -= next.x - current.x;
            }
            if scrolls_y {
                next.y = (current.y + available.y).clamp(0.0, overflow_y);
                rest.y -= next.y - current.y;
            }
        }
        if smooth {
            if next != current {
                state.wheel(next, now, preference);
            }
        } else {
            state.jump(next);
        }
        state.constrain(
            ui_core::input::scroll::ScrollOffset {
                x: if clip.x.is_scroll_container() {
                    overflow_x
                } else {
                    0.0
                },
                y: if clip.y.is_scroll_container() {
                    overflow_y
                } else {
                    0.0
                },
            },
            now,
        );
        state.clear_feedback(next.x != current.x, next.y != current.y);
        if advanced || rest != delta {
            self.scrolled_since.insert(route);
        }
        self.geometry_pending |= advanced;
        Some(rest)
    }

    /// Move the focused scroll chain by one keyboard step.
    ///
    /// The router runs first: a control that owns the arrow, or a spatial target in that
    /// direction, keeps the key. Only then does the nearest engine-owned scroller move.
    fn keyboard_scroll(&mut self, event: &Event, now: f64) -> bool {
        let key = match event {
            Event::KeyPressed { key } | Event::KeyRepeated { key } => *key,
            _ => return false,
        };
        let modifiers = self.router.modifiers();
        if modifiers.ctrl || modifiers.alt || modifiers.logo {
            return false;
        }
        const STEP: f32 = 40.0;
        let delta = match key {
            ui_core::Key::Up => Point::new(0.0, -STEP),
            ui_core::Key::Down => Point::new(0.0, STEP),
            ui_core::Key::Left => Point::new(-STEP, 0.0),
            ui_core::Key::Right => Point::new(STEP, 0.0),
            _ => return false,
        };
        let Some(mut current) = self.router.focused() else {
            return false;
        };
        let mut rest = delta;
        let mut moved = false;
        loop {
            let Some(node) = self.reconciler.node(current) else {
                break;
            };
            if node.sense().contains(Sense::SCROLL) && !node.sense().contains(Sense::SCROLL_OWNED) {
                break;
            }
            if self.owns_scroll(current)
                && let Some(left) = self.scroll_owned_delta(current, rest, true, false, now)
            {
                moved |= left != rest;
                rest = left;
            }
            if rest == Point::ZERO {
                break;
            }
            let Some(parent) = self.reconciler.visual_parent(current) else {
                break;
            };
            current = parent;
        }
        self.geometry_pending |= moved;
        moved
    }

    /// Send a wheel step to the scrollers under `pos`, innermost first, passing on what
    /// each one could not take.
    fn wheel_chain(&mut self, pos: Point, delta: Point, input: ScrollInput, now: f64) -> bool {
        let Some(id) = self.wheel_start(pos) else {
            return false;
        };
        self.scroll_chain(id, delta, ScrollGesture::Wheel(input), now)
    }

    fn scroll_chain(
        &mut self,
        mut id: NodeId,
        delta: Point,
        gesture: ScrollGesture,
        now: f64,
    ) -> bool {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return false;
        }
        let mut rest = delta;
        let mut moved = false;
        let mut feedback_x = None;
        let mut feedback_y = None;
        loop {
            let Some(node) = self.reconciler.node(id) else {
                break;
            };
            let parent = self.reconciler.visual_parent(id);
            if node.sense().contains(Sense::SCROLL) && !node.sense().contains(Sense::SCROLL_OWNED) {
                break;
            }
            if let ScrollGesture::Pan { button, .. } = gesture
                && self.owns_scroll(id)
                && !crate::scroll::pan_buttons(node, self.style_env.as_deref()).contains(button)
            {
                break;
            }
            let smooth = crate::scroll::wheel_smoothing(node, self.style_env.as_deref())
                && gesture.smooths();
            let boundary = self.owns_scroll(id).then(|| {
                (
                    node.overscroll_behavior(),
                    self.scroll_range(id).map(|(clip, _, _)| clip),
                )
            });
            let incoming = rest;
            if let Some(left) =
                self.scroll_owned_delta(id, rest, gesture.maps_vertical(), smooth, now)
            {
                moved |= left != rest;
                rest = left;
            }
            if let Some(((horizontal, vertical), Some(clip))) = boundary {
                use ui_core::input::scroll::OverscrollBehavior;
                if gesture.maps_vertical()
                    && clip.x == Overflow::Scroll
                    && clip.y != Overflow::Scroll
                    && incoming.x == 0.0
                {
                    feedback_y = Some((id, true));
                    if horizontal != OverscrollBehavior::Auto {
                        if horizontal == OverscrollBehavior::Contain {
                            moved |=
                                self.stretch_feedback(id, Point::new(0.0, rest.y), true, gesture);
                        }
                        rest.y = 0.0;
                        feedback_y = None;
                    }
                } else {
                    if clip.x == Overflow::Scroll {
                        feedback_x = Some((id, false));
                    }
                    if clip.y == Overflow::Scroll {
                        feedback_y = Some((id, false));
                    }
                    if clip.x.is_scroll_container() && horizontal != OverscrollBehavior::Auto {
                        if horizontal == OverscrollBehavior::Contain {
                            moved |=
                                self.stretch_feedback(id, Point::new(rest.x, 0.0), false, gesture);
                        }
                        rest.x = 0.0;
                        feedback_x = None;
                    }
                    if clip.y.is_scroll_container() && vertical != OverscrollBehavior::Auto {
                        if vertical == OverscrollBehavior::Contain {
                            moved |=
                                self.stretch_feedback(id, Point::new(0.0, rest.y), false, gesture);
                        }
                        rest.y = 0.0;
                        feedback_y = None;
                    }
                }
            }
            if rest.x.abs() < 0.01 && rest.y.abs() < 0.01 {
                break;
            }
            let Some(parent) = parent else {
                break;
            };
            id = parent;
        }
        if let Some((id, mapped)) = feedback_x {
            moved |= self.stretch_feedback(id, Point::new(rest.x, 0.0), mapped, gesture);
        }
        if let Some((id, mapped)) = feedback_y {
            moved |= self.stretch_feedback(id, Point::new(0.0, rest.y), mapped, gesture);
        }
        moved
    }

    fn stretch_feedback(
        &mut self,
        id: NodeId,
        delta: Point,
        mapped: bool,
        gesture: ScrollGesture,
    ) -> bool {
        let (horizontal, vertical) = gesture.feedback_axes();
        let Some(node) = self.reconciler.node(id) else {
            return false;
        };
        let preference =
            crate::scroll::motion_preference(node, self.style_env.as_deref(), self.anim.motion());
        if preference.reduce
            || crate::scroll::edge_effect(node, self.style_env.as_deref())
                != ui_core::input::scroll::EdgeEffect::Elastic
        {
            return false;
        }
        let key = Self::scroll_key(node);
        let Some((clip, _, viewport)) = self.scroll_range(id) else {
            return false;
        };
        let feedback = ui_core::input::scroll::ScrollOffset {
            x: if clip.x == Overflow::Scroll {
                if mapped && vertical {
                    delta.y
                } else if horizontal {
                    delta.x
                } else {
                    0.0
                }
            } else {
                0.0
            },
            y: if clip.y == Overflow::Scroll && vertical {
                delta.y
            } else {
                0.0
            },
        };
        let Some(state) = self.scroll_state_mut(id) else {
            return false;
        };
        let changed = state.stretch(
            feedback,
            ui_core::input::scroll::ScrollOffset {
                x: viewport.w,
                y: viewport.h,
            },
            mapped,
        );
        if changed {
            self.scrolled_since.insert(key);
        }
        changed
    }

    /// Write the stored offsets into the nodes the wheel left them on.
    ///
    /// Routes survive re-declarations while node ids do not, so each route is resolved
    /// against this frame's tree. Values are snapped to the physical text grid so glyphs
    /// stay on the pixels paint draws them at.
    fn apply_scroll_offsets(&mut self, scale: f32) -> bool {
        if self.scrolls.is_empty() {
            return false;
        }
        let grid = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let entries: Vec<(Id, ui_core::cx::ScrollOffset, bool)> = self
            .scrolls
            .iter()
            .map(|(id, state)| {
                (
                    *id,
                    state.visual_offset(),
                    state.visual_offset() != state.offset,
                )
            })
            .collect();
        let mut gone = Vec::new();
        let mut changed = false;
        for (route, offset, elastic) in entries {
            match LayoutStore::find_by_id(&self.reconciler, route) {
                Some(id) => {
                    let offset = Point::new(
                        (offset.x * grid).round() / grid,
                        (offset.y * grid).round() / grid,
                    );
                    changed |= LayoutStore::geometry(&self.reconciler, id).is_some_and(|view| {
                        view.scroll != offset || view.scroll_elastic != elastic
                    });
                    self.reconciler.set_scroll_elastic(id, elastic);
                    LayoutStore::set_scroll(&mut self.reconciler, id, offset)
                }
                None => gone.push(route),
            }
        }
        for route in gone {
            self.scrolls.remove(&route);
        }
        if changed {
            self.engine.open_geometry_demand();
        }
        changed
    }

    fn refresh_geometry(&mut self, root: ui_core::NodeId, viewport: Rect) {
        if !self.engine.has_geometry_demand() {
            return;
        }
        self.engine
            .refresh_geometry(&mut self.reconciler, root, viewport);
    }

    /// The committed layout's scroll geometry, keyed by the author id a control names.
    ///
    /// The build reads last frame's extent and viewport, this frame's stored offset, and
    /// whether a wheel or reveal moved it since the previous read.
    fn scroll_geometry(&mut self) -> Vec<ui_core::cx::ScrollGeom> {
        let mut scrolls = Vec::new();
        for id in self.reconciler.scroll_candidates() {
            let Some(node) = self.reconciler.node(*id) else {
                continue;
            };
            if self.owns_scroll(*id)
                && let Some(view) = LayoutStore::geometry(&self.reconciler, *id)
            {
                let key = Self::scroll_key(node);
                let offset = self.scroll_state(*id).map(|state| state.offset).unwrap_or(
                    ui_core::cx::ScrollOffset {
                        x: view.scroll.x,
                        y: view.scroll.y,
                    },
                );
                let (_, extent, viewport) =
                    self.scroll_range(*id)
                        .unwrap_or((Clip::default(), Size::ZERO, Size::ZERO));
                scrolls.push(ui_core::cx::ScrollGeom {
                    id: key,
                    extent_w: extent.w,
                    extent_h: extent.h,
                    viewport_w: viewport.w,
                    viewport_h: viewport.h,
                    offset_x: offset.x,
                    offset_y: offset.y,
                    active: self.scrolled_since.contains(&key),
                });
            }
        }
        self.scrolled_since.clear();
        scrolls
    }

    /// Apply build requests after current content ranges are available.
    fn apply_scroll_requests(&mut self, requests: Vec<ui_core::cx::ScrollRequest>, now: f64) {
        for request in requests {
            let Some(id) = LayoutStore::find_by_id(&self.reconciler, request.id) else {
                continue;
            };
            if self.scroll_range_waits(id) {
                self.waiting_scrolls
                    .push(WaitingScroll::Declaration(request, id));
            } else if let Err(error) = self.apply_scroll_options(id, request.options, now) {
                log::debug!("compatibility scroll request: {error}");
            }
        }
    }

    fn scroll_range_waits(&self, id: NodeId) -> bool {
        matches!(
            self.reconciler.viewport_extent_state(id),
            Some(
                ui_core::ViewportExtentState::Provisional | ui_core::ViewportExtentState::Suspended
            )
        )
    }

    fn resume_waiting_scrolls(&mut self, now: f64) -> bool {
        let mut applied = false;
        for waiting in std::mem::take(&mut self.waiting_scrolls) {
            let id = match &waiting {
                WaitingScroll::Operation(_, id) | WaitingScroll::Declaration(_, id) => *id,
            };
            let mut current = Some(id);
            let mut alive = true;
            while let Some(ancestor) = current {
                let Some(node) = self.reconciler.node(ancestor).filter(|node| !node.held) else {
                    alive = false;
                    break;
                };
                current = node.parent;
            }
            let removed = ui_core::input::scroll::ScrollError::Target(
                ui_core::tree::reference::TargetError::Removed,
            );
            let resolution = match &waiting {
                WaitingScroll::Operation(operation, _) => operation
                    .resolve(&self.reconciler)
                    .and_then(|resolved| if resolved == id { Ok(()) } else { Err(removed) }),
                WaitingScroll::Declaration(_, _) => Ok(()),
            };
            if let Err(error) = resolution {
                if let WaitingScroll::Operation(operation, _) = waiting {
                    operation.complete(Err(error));
                }
                continue;
            }
            if alive && self.scroll_range_waits(id) {
                self.waiting_scrolls.push(waiting);
                continue;
            }
            match waiting {
                WaitingScroll::Operation(operation, _) => {
                    let result = if alive {
                        self.apply_scroll_operation(id, &operation, now)
                    } else {
                        Err(removed)
                    };
                    applied |= result == Ok(ui_core::input::scroll::ScrollOutcome::Applied);
                    self.complete_scroll_operation(operation, id, result);
                }
                WaitingScroll::Declaration(request, _) if alive => {
                    match self.apply_scroll_options(id, request.options, now) {
                        Ok(outcome) => {
                            applied |= outcome == ui_core::input::scroll::ScrollOutcome::Applied
                        }
                        Err(error) => log::debug!("waiting declaration scroll request: {error}"),
                    }
                }
                WaitingScroll::Declaration(_, _) => {
                    // Declaration requests have no completion observer and cannot retarget a replacement.
                }
            }
        }
        applied
    }

    fn apply_scroll_options(
        &mut self,
        id: NodeId,
        options: ui_core::input::scroll::ScrollToOptions,
        now: f64,
    ) -> Result<ui_core::input::scroll::ScrollOutcome, ui_core::input::scroll::ScrollError> {
        if matches!(
            self.reconciler.viewport_extent_state(id),
            Some(ui_core::ViewportExtentState::Failed(_))
        ) {
            return Err(ui_core::input::scroll::ScrollError::InvalidGeometry);
        }
        if !self.owns_scroll(id) {
            return Err(ui_core::input::scroll::ScrollError::NotScrollable);
        }
        let Some((clip, extent, viewport)) = self.scroll_range(id) else {
            return Err(ui_core::input::scroll::ScrollError::NotScrollable);
        };
        let Some(node) = self.reconciler.node(id) else {
            return Err(ui_core::input::scroll::ScrollError::NotScrollable);
        };
        let preference =
            crate::scroll::motion_preference(node, self.style_env.as_deref(), self.anim.motion());
        let behavior = if options.behavior == ui_core::input::scroll::ScrollBehavior::Auto {
            node.scroll_behavior()
        } else {
            options.behavior
        };
        let mut current = self.pan.as_ref().map(|pan| pan.target);
        while let Some(target) = current {
            if target == id {
                self.cancel_pan(now);
                break;
            }
            current = self.reconciler.visual_parent(target);
        }
        self.collection_alignments.remove(&id);
        let state = self
            .scroll_state_mut(id)
            .ok_or(ui_core::input::scroll::ScrollError::NotScrollable)?;
        state.advance(now, preference);
        let target = options.position(state.offset);
        let target = ui_core::input::scroll::ScrollOffset {
            x: Self::in_range(target.x, clip.x, extent.w, viewport.w),
            y: Self::in_range(target.y, clip.y, extent.h, viewport.h),
        };
        let previous = state.offset;
        let destination = state.programmatic_target();
        let changed = state.request(target, behavior, now, preference);
        Ok(
            if changed || target != destination || previous != state.offset {
                ui_core::input::scroll::ScrollOutcome::Applied
            } else {
                ui_core::input::scroll::ScrollOutcome::Unchanged
            },
        )
    }

    fn apply_scroll_operation(
        &mut self,
        node: NodeId,
        operation: &ui_core::input::scroll::request::ScrollOperation,
        now: f64,
    ) -> Result<ui_core::input::scroll::ScrollOutcome, ui_core::input::scroll::ScrollError> {
        let current = self
            .scroll_state(node)
            .map_or(Default::default(), |state| state.offset);
        let options = operation.options(&self.reconciler, node, current)?;
        self.apply_scroll_options(node, options, now)
    }

    fn complete_scroll_operation(
        &mut self,
        operation: ui_core::input::scroll::request::ScrollOperation,
        node: NodeId,
        result: Result<ui_core::input::scroll::ScrollOutcome, ui_core::input::scroll::ScrollError>,
    ) {
        operation.complete(result);
        if result.is_ok() && operation.is_collection() {
            self.collection_alignments.insert(node, operation);
        }
    }

    fn settle_collection_alignments(&mut self, now: f64) -> bool {
        let ready = self.scene_ready();
        let mut changed = false;
        for (node, operation) in std::mem::take(&mut self.collection_alignments) {
            if operation.resolve(&self.reconciler) != Ok(node) {
                continue;
            }
            if !ready {
                self.collection_alignments.insert(node, operation);
                continue;
            }
            let Some((clip, extent, viewport)) = self.scroll_range(node) else {
                continue;
            };
            let Some(state) = self.scroll_state(node) else {
                continue;
            };
            let options =
                match operation.options(&self.reconciler, node, state.programmatic_target()) {
                    Ok(options) => options,
                    Err(error) => {
                        log::debug!("retired collection alignment: {error}");
                        continue;
                    }
                };
            let position = options.position(state.programmatic_target());
            let target = ui_core::input::scroll::ScrollOffset {
                x: Self::in_range(position.x, clip.x, extent.w, viewport.w),
                y: Self::in_range(position.y, clip.y, extent.h, viewport.h),
            };
            let Some(state) = self.scroll_state_mut(node) else {
                continue;
            };
            let corrected = state.retarget(target, now);
            if corrected || state.is_animating() {
                self.collection_alignments.insert(node, operation);
            }
            changed |= corrected;
        }
        changed
    }

    fn apply_scroll_operations(&mut self, now: f64) -> bool {
        let operations = self.reconciler.take_scroll_operations();
        let mut applied = self.resume_waiting_scrolls(now);
        for operation in operations {
            let resolved = operation.resolve(&self.reconciler);
            let result = match resolved {
                Ok(node) if self.scroll_range_waits(node) => {
                    self.waiting_scrolls
                        .push(WaitingScroll::Operation(operation, node));
                    continue;
                }
                Ok(node) => self.apply_scroll_operation(node, &operation, now),
                Err(error) => Err(error),
            };
            applied |= result == Ok(ui_core::input::scroll::ScrollOutcome::Applied);
            if let Ok(node) = resolved {
                self.complete_scroll_operation(operation, node, result);
            } else {
                operation.complete(result);
            }
        }
        for request in self.reconciler.take_id_scrolls() {
            let Some(id) = LayoutStore::find_by_id(&self.reconciler, request.id) else {
                continue;
            };
            if self.scroll_range_waits(id) {
                self.waiting_scrolls
                    .push(WaitingScroll::Declaration(request, id));
                continue;
            }
            match self.apply_scroll_options(id, request.options, now) {
                Ok(outcome) => {
                    applied |= outcome == ui_core::input::scroll::ScrollOutcome::Applied;
                }
                Err(error) => log::debug!("handler scroll request: {error}"),
            }
        }
        applied
    }

    /// Advance travelling scrolls to `now`.
    fn advance_scroll_settles(&mut self, now: f64) {
        if self.pan.as_ref().is_some_and(|pan| !self.pan_is_live(pan)) {
            self.cancel_pan(now);
        }
        for (id, viewport) in &mut self.editor_offsets {
            let Some(node) = self.reconciler.node(*id) else {
                continue;
            };
            let preference = crate::scroll::motion_preference(
                node,
                self.style_env.as_deref(),
                self.anim.motion(),
            );
            if !crate::scroll::wheel_smoothing(node, self.style_env.as_deref()) {
                viewport.motion.cancel_wheel();
            }
            if !crate::scroll::kinetic_scrolling(node, self.style_env.as_deref()) {
                viewport.motion.cancel_kinetic();
            }
            let boundary = node.overscroll_behavior();
            let elastic = crate::scroll::edge_effect(node, self.style_env.as_deref())
                == ui_core::input::scroll::EdgeEffect::Elastic
                && !preference.reduce;
            viewport.motion.configure_feedback(
                ui_core::input::scroll::ScrollOffset {
                    x: viewport.size.w,
                    y: viewport.size.h,
                },
                (
                    elastic
                        && viewport.content_size.w > viewport.size.w
                        && boundary.0 != ui_core::input::scroll::OverscrollBehavior::None,
                    elastic && boundary.1 != ui_core::input::scroll::OverscrollBehavior::None,
                ),
            );
            if viewport.motion.advance(now, preference) {
                self.scrolled_since.insert(Self::scroll_key(node));
            }
        }
        for (route, state) in &mut self.scrolls {
            let mut preference = self.anim.motion();
            if let Some(node) = LayoutStore::find_by_id(&self.reconciler, *route)
                .and_then(|id| self.reconciler.node(id))
            {
                if !crate::scroll::kinetic_scrolling(node, self.style_env.as_deref()) {
                    state.cancel_kinetic();
                }
                if !crate::scroll::wheel_smoothing(node, self.style_env.as_deref()) {
                    state.cancel_wheel();
                }
                preference =
                    crate::scroll::motion_preference(node, self.style_env.as_deref(), preference);
                let boundary = node.overscroll_behavior();
                let range = LayoutStore::geometry(&self.reconciler, node.id).map(|view| {
                    (
                        view.clip,
                        Size::new(
                            (view.rect.size.w - view.used_inset.left - view.used_inset.right)
                                .max(0.0),
                            (view.rect.size.h - view.used_inset.top - view.used_inset.bottom)
                                .max(0.0),
                        ),
                    )
                });
                let elastic = crate::scroll::edge_effect(node, self.style_env.as_deref())
                    == ui_core::input::scroll::EdgeEffect::Elastic
                    && !preference.reduce;
                state.configure_feedback(
                    range.map_or(Default::default(), |(_, viewport)| {
                        ui_core::input::scroll::ScrollOffset {
                            x: viewport.w,
                            y: viewport.h,
                        }
                    }),
                    (
                        elastic
                            && boundary.0 != ui_core::input::scroll::OverscrollBehavior::None
                            && range.is_some_and(|(clip, _)| clip.x == Overflow::Scroll),
                        elastic
                            && boundary.1 != ui_core::input::scroll::OverscrollBehavior::None
                            && range.is_some_and(|(clip, _)| clip.y == Overflow::Scroll),
                    ),
                );
            }
            if state.advance(now, preference) {
                self.scrolled_since.insert(*route);
            }
        }
        self.reconcile_scroll_offsets(now);
    }

    /// The name an app uses for this scroller: its declared id when it has one, else the
    /// path-derived route that survives re-declaration.
    fn scroll_key(node: &ui_core::tree::template::Node) -> Id {
        node.style
            .as_ref()
            .and_then(|facts| facts.node_id)
            .unwrap_or(node.route)
    }

    fn in_range(value: f32, overflow: Overflow, extent: f32, viewport: f32) -> f32 {
        if overflow.is_scroll_container() {
            value.clamp(0.0, (extent - viewport).max(0.0))
        } else {
            0.0
        }
    }

    /// Bring stored offsets back inside the range this frame's layout gives them, and
    /// forget scrollers whose declaration is gone.
    fn reconcile_scroll_offsets(&mut self, now: f64) {
        let routes: Vec<Id> = self.scrolls.keys().copied().collect();
        for route in routes {
            let Some(id) = LayoutStore::find_by_id(&self.reconciler, route) else {
                self.scrolls.remove(&route);
                continue;
            };
            if self
                .reconciler
                .viewport_extent_state(id)
                .is_some_and(|state| state != ui_core::ViewportExtentState::Valid)
            {
                continue;
            }
            let Some((clip, extent, viewport)) = self.scroll_range(id) else {
                continue;
            };
            if !self.owns_scroll(id) {
                self.scrolls.remove(&route);
                continue;
            }
            let Some(state) = self.scrolls.get_mut(&route) else {
                continue;
            };
            state.constrain(
                ui_core::cx::ScrollOffset {
                    x: if clip.x.is_scroll_container() {
                        (extent.w - viewport.w).max(0.0)
                    } else {
                        0.0
                    },
                    y: if clip.y.is_scroll_container() {
                        (extent.h - viewport.h).max(0.0)
                    } else {
                        0.0
                    },
                },
                now,
            );
        }
    }

    /// Move every engine-owned scroller above each requested node, innermost first.
    fn apply_bring_requests(&mut self, requests: Vec<Id>) -> bool {
        let mut changed = false;
        for id in requests {
            let Some(node) = LayoutStore::find_by_id(&self.reconciler, id) else {
                continue;
            };
            let Some(rect) = LayoutStore::geometry(&self.reconciler, node).map(|view| view.rect)
            else {
                continue;
            };
            changed |= self.reveal_rect(
                node,
                rect,
                ui_core::input::scroll::ScrollBehavior::Auto,
                0.0,
            );
        }
        changed
    }

    /// The least move of each scroller above `node` that shows `rect` whole.
    fn reveal_rect(
        &mut self,
        node: NodeId,
        rect: Rect,
        behavior: ui_core::input::scroll::ScrollBehavior,
        ring: f32,
    ) -> bool {
        use ui_core::input::scroll::ScrollBehavior;

        let mut current = self.reconciler.visual_parent(node);
        let mut moved = Point::ZERO;
        let mut changed = false;
        while let Some(parent_id) = current {
            let Some(parent) = self.reconciler.node(parent_id) else {
                break;
            };
            current = self.reconciler.visual_parent(parent_id);
            if !self.owns_scroll(parent_id) {
                continue;
            }
            let key = Self::scroll_key(parent);
            let behavior = match behavior {
                ScrollBehavior::Auto => parent.scroll_behavior(),
                behavior => behavior,
            };
            let preference = crate::scroll::motion_preference(
                parent,
                self.style_env.as_deref(),
                self.anim.motion(),
            );
            let Some(view) = LayoutStore::geometry(&self.reconciler, parent_id) else {
                continue;
            };
            let (clip, extent, viewport) = (
                view.clip,
                view.scroll_extent.unwrap_or(Size::ZERO),
                Size::new(
                    (view.rect.size.w - view.used_inset.left - view.used_inset.right).max(0.0),
                    (view.rect.size.h - view.used_inset.top - view.used_inset.bottom).max(0.0),
                ),
            );
            let applied = ui_core::cx::ScrollOffset {
                x: view.scroll.x,
                y: view.scroll.y,
            };
            let pad = view.used_inset;
            let box_rect = view.rect;
            let intended = self
                .scrolls
                .get(&key)
                .map(|state| {
                    if behavior == ScrollBehavior::Smooth {
                        state.programmatic_target()
                    } else {
                        state.offset
                    }
                })
                .unwrap_or(applied);
            let left = rect.min_x() + moved.x - (box_rect.min_x() + pad.left) + applied.x - ring;
            let top = rect.min_y() + moved.y - (box_rect.min_y() + pad.top) + applied.y - ring;
            let right = left + rect.size.w + ring * 2.0;
            let bottom = top + rect.size.h + ring * 2.0;
            let mut next = intended;
            if clip.x.is_scroll_container() {
                next.x = Self::reveal(left, right, intended.x, viewport.w, extent.w);
            }
            if clip.y.is_scroll_container() {
                next.y = Self::reveal(top, bottom, intended.y, viewport.h, extent.h);
            }
            moved.x -= next.x - applied.x;
            moved.y -= next.y - applied.y;
            if next != applied
                || self
                    .scrolls
                    .get(&key)
                    .is_some_and(ScrollState::is_animating)
            {
                self.collection_alignments.remove(&parent_id);
                let state = self.scrolls.entry(key).or_default();
                if state.request(next, behavior, self.now, preference) {
                    self.scrolled_since.insert(key);
                    changed = true;
                }
            }
        }
        changed
    }

    /// The offset that shows `[start, end]` in a viewport `view` long, moving as little as
    /// possible and never past the content's end.
    fn reveal(start: f32, end: f32, current: f32, view: f32, extent: f32) -> f32 {
        let mut offset = current;
        if start < offset {
            offset = start;
        } else if end > offset + view {
            offset = end - view;
        }
        offset.clamp(0.0, (extent - view).max(0.0))
    }

    fn settle_focus(&mut self, requests: Vec<Id>) -> bool {
        self.router.settle_interactions(&self.reconciler, self.now);
        let targets = requests
            .into_iter()
            .filter_map(|id| LayoutStore::find_by_id(&self.reconciler, id))
            .chain(self.reconciler.take_focus_requests());
        let changed = self.router.settle_focus(&self.reconciler, targets);
        let focused = self.router.focused();
        let moved = changed || (self.router.focus_visible() && focused != self.revealed_focus);
        self.revealed_focus = focused;
        moved
    }

    /// The routing facts a frame repaints on; compared before and after an event.
    fn route_key(&self) -> RouteKey {
        RouteKey {
            hovered: self.router.hovered(),
            pressed: self.router.pressed(),
            focused: self.router.focused(),
            focus_visible: self.router.focus_visible(),
            captured: self.router.captured(),
            dragging: self.router.dragging(),
            drag_target: self.router.drag_target(),
            shortcut: self.router.pending_shortcut(),
        }
    }

    /// This frame's routed state, translated from the router's nodes to declaration paths.
    fn routing(&mut self) -> ui_core::cx::Routing {
        let mut routing = ui_core::cx::Routing::default();
        if let Some(hit) = self.router.hovered() {
            routing.hovered = self.reconciler.node(hit).map(|node| node.route);
            routing.hovered_scopes = self.reconciler.component_scopes(hit);
            let mut current = Some(hit);
            while let Some(id) = current {
                let Some(node) = self.reconciler.node(id) else {
                    break;
                };
                routing.hovered_path.push(node.route);
                if let Some(authored) = node.style.as_ref().and_then(|style| style.node_id)
                    && authored != node.route
                {
                    routing.hovered_path.push(authored);
                }
                current = node.parent;
            }
            routing.hovered_path.reverse();
        }
        if let Some(pressed) = self.router.pressed() {
            routing.pressed = self.reconciler.node(pressed).map(|node| node.route);
            let mut current = Some(pressed);
            while let Some(id) = current {
                let Some(node) = self.reconciler.node(id) else {
                    break;
                };
                routing.pressed_path.push(node.route);
                if let Some(authored) = node.style.as_ref().and_then(|style| style.node_id)
                    && authored != node.route
                {
                    routing.pressed_path.push(authored);
                }
                current = node.parent;
            }
            routing.pressed_path.reverse();
        }
        if let Some(focused) = self.router.focused() {
            routing.focused = self.reconciler.node(focused).map(|node| node.route);
            routing.focused_scopes = self.reconciler.component_scopes(focused);
        }
        if self.router.selecting().is_none()
            && let Some(owner) = self.router.captured()
        {
            routing.drag_owner = self.reconciler.node(owner).map(|node| node.route);
            routing.dragging_scopes = self.reconciler.component_scopes(owner);
            routing.drag_started = self.router.dragging();
        }
        if let Some(target) = self.router.drag_target() {
            routing.drag_target = self.reconciler.node(target).map(|node| node.route);
            routing.drag_target_scopes = self.reconciler.component_scopes(target);
        }
        routing.shortcut = self
            .router
            .take_shortcut()
            .and_then(|(owner, id)| self.reconciler.node(owner).map(|node| (node.route, id)));
        routing.focus_visible = self.router.focus_visible();
        if let Some(node) = self.router.focused()
            && let Some(editor) = self.reconciler.editor(node)
            && let Some(owner) = self.reconciler.node(node).map(|node| {
                node.style
                    .as_ref()
                    .and_then(|style| style.node_id)
                    .unwrap_or(node.route)
            })
        {
            editor.with(|editor| {
                let value = editor.value();
                routing.caret = Some((owner, value.selection.caret.offset));
                routing.selection = Rc::from([(owner, value.selection)]);
                routing.preedit = editor.preedit().cloned().map(|preedit| (owner, preedit));
                if routing.shortcut.is_some() {
                    routing.input = Some((owner, value.text.clone()));
                    routing.shortcut_selection = Some((owner, value.selection));
                }
            });
        }
        routing.disabled = self
            .reconciler
            .nodes()
            .filter(|node| node.is_disabled())
            .map(|node| node.route)
            .collect();
        routing
    }

    /// The areas this tree consumes, for a surface that shapes its own input region.
    pub fn consumer_areas(&self) -> Vec<Rect> {
        if let Some(area) = self.reconciler.modal_input_area() {
            return vec![area];
        }
        let mut areas = Vec::new();
        for node in self.reconciler.nodes() {
            if node.held {
                continue;
            }
            if node.hit_behavior() != ui_core::input::hit::HitBehavior::Opaque {
                continue;
            }
            if let Some(area) =
                ui_core::render::transform::template_bounds(&self.reconciler, node.id)
                && !area.is_empty()
            {
                areas.push(area);
            }
        }
        areas
    }

    /// Build this frame: declare, render, lay out, paint, resolve and diff.
    ///
    /// `view` is the app's root for this frame, built against this lane's context.
    pub fn build(
        &mut self,
        (width, height): (u32, u32),
        scale: f32,
        now: f64,
        step: f32,
        pointer: Option<Point>,
        view: impl FnOnce(&mut Cx<'_>) -> ui_core::view::View,
    ) -> ui_core::render::damage::Damage {
        self.update((width, height), scale, now, step, pointer, view);
        let _lease = self.produce_scene(crate::present::FramePermit::offscreen(), now);
        self.surface.damage().clone()
    }

    pub(crate) fn scene_pending(&self) -> bool {
        self.scene_pending
    }

    fn logical_scroll_offsets(&self) -> Vec<(NodeId, Point)> {
        self.scrolls
            .iter()
            .filter_map(|(route, state)| {
                LayoutStore::find_by_id(&self.reconciler, *route)
                    .map(|node| (node, Point::new(state.offset.x, state.offset.y)))
            })
            .collect()
    }

    fn scene_ready_with_offsets(&self, logical_offsets: &[(NodeId, Point)]) -> bool {
        self.reconciler
            .viewports_ready_for_paint(self.scale, logical_offsets)
    }

    pub(crate) fn scene_ready(&self) -> bool {
        self.scene_ready_with_offsets(&self.logical_scroll_offsets())
    }

    pub(crate) fn update(
        &mut self,
        (width, height): (u32, u32),
        scale: f32,
        now: f64,
        step: f32,
        pointer: Option<Point>,
        view: impl FnOnce(&mut Cx<'_>) -> ui_core::view::View,
    ) {
        if self.committed_viewport != Some(((width, height), scale)) {
            self.reconciler.invalidate_viewport();
        }
        let feedback_only = self.committed_viewport == Some(((width, height), scale))
            && self.reconciler.indications_need_frame()
            && !self.has_pending_update()
            && !self.animating
            && !self.scrolls.values().any(ScrollState::is_animating)
            && !self
                .editor_offsets
                .values()
                .any(|viewport| viewport.motion.is_animating())
            && self.editor_selection_velocity() == Point::ZERO
            && !self.reconciler.has_component_motion(&self.anim, now);
        self.pointer = pointer;
        self.scale = scale;
        self.now = now;
        self.committed_viewport = Some(((width, height), scale));
        self.scene_pending = true;
        self.input_pending = false;
        self.geometry_pending = false;
        self.anim.begin_frame();
        self.anim.advance(now);
        if let Some(preference) = crate::style_pass::motion_preference(self.style_env.as_deref()) {
            self.anim
                .set_motion(ui_core::reactive::anim::MotionPreference::new(
                    matches!(preference, ui_core::view::MotionPreference::Reduced),
                    1.0,
                ));
        }
        self.advance_scroll_settles(now);
        let routing_changed = std::mem::take(&mut self.routing_changed);
        let routing = self.routing();
        let scroll_geometry = self.scroll_geometry();
        let editors = self
            .reconciler
            .editor_nodes()
            .iter()
            .filter_map(|id| {
                let node = self.reconciler.node(*id)?;
                self.reconciler.editor(*id).map(|editor| {
                    (
                        node.style
                            .as_ref()
                            .and_then(|style| style.node_id)
                            .unwrap_or(node.route),
                        editor.stamp(*id),
                    )
                })
            })
            .collect();
        let mut cx = Cx::new(
            &mut self.anim,
            self.surface.frame(),
            width,
            height,
            now,
            step,
            scale,
            pointer,
        );
        cx.attach_signals(Rc::clone(&self.signals));
        self.reconciler.prepare_build(&mut cx);
        cx.set_scrolls(scroll_geometry);
        cx.set_editors(editors, std::mem::take(&mut self.edit_results));
        cx.route(routing);
        cx.attach_style_resolver(
            self.style_resolver
                .clone()
                .map(|resolver| resolver as Rc<dyn ui_core::style::StyleResolver>),
            self.style_env.clone(),
        );
        if feedback_only && !self.reconciler.frame_dependencies_moved(&mut cx) {
            self.reconciler.publish_retained_resources(&cx);
            self.surface.declare(&cx);
            drop(cx);
            self.update_indications(now);
            return;
        }
        self.engine.open_geometry_demand();
        // 每帧验证快照读取；provider 写入也可能与尺寸或时钟变化同时发生。
        // 信号与快照只重建读取者，未读取 provider 的组件只需样式 pass。
        self.reconciler.invalidate_changed_dependencies(&mut cx);
        let partial = self.reconciler.rebuild_pending_scopes(&mut cx);
        let style_only = partial == ui_core::BuildOutcome::NoBuildNeeded
            && self.reconciler.root().is_some()
            && (routing_changed || self.reconciler.has_pending_style());
        // A supplied root callback may carry untracked application state. Reconcile
        // its declaration without invalidating cached component recipes.
        let full = !style_only && partial != ui_core::BuildOutcome::Rebuilt;
        if full {
            self.reconciler.prepare_build(&mut cx);
            // The declaration reads the root style layer — translations and the initial
            // preferences — so the render runs inside it rather than beside it.
            let reconciler = &mut self.reconciler;
            let run = |cx: &mut Cx<'_>| {
                let root = view(cx);
                reconciler.render(root, cx);
            };
            match self.style_env.clone() {
                Some(env) => {
                    cx.with_env(env, run);
                }
                None => run(&mut cx),
            }
        } else if style_only {
            self.reconciler.restyle(&mut cx);
        }
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!(
                "[phase] components={} root_declarations={} restyles={}",
                cx.component_executions(),
                usize::from(full),
                usize::from(style_only)
            );
        }
        // Paint values a transition is moving are advanced before layout, so this frame
        // draws them and the next one is asked for while they still travel.
        self.surface
            .retain_outgoing_resources(self.reconciler.retired_resources());
        self.animating = self.reconciler.advance_paint(&mut cx);
        self.surface
            .retain_outgoing_resources(self.reconciler.retired_resources());
        self.surface.declare(&cx);
        self.output.extend_requests(cx.take_host_requests());
        let scroll_requests = cx.take_scroll_requests();
        let mut bring_requests = cx.take_bring_requests();
        let mut focus_requests = cx.take_focus_requests();
        let edits = cx.take_input_edits();
        self.apply_input_edits(edits);
        let viewport = Rect::new(0.0, 0.0, width as f32, height as f32);
        let mut lazy_rounds = 8usize;
        self.advance_scroll_settles(now);
        self.apply_scroll_offsets(scale);
        if let Some(root) = self.reconciler.root() {
            if self.reconciler.has_pending_layout() {
                self.engine.solve(
                    &mut self.reconciler,
                    root,
                    Constraints::loose(viewport.size),
                );
            } else {
                self.refresh_geometry(root, viewport);
            }
            let (focus, bring) = self.settle_lazy_viewports(viewport, scale, now, &mut lazy_rounds);
            focus_requests.extend(focus);
            bring_requests.extend(bring);
            self.resume_waiting_scrolls(now);
            self.apply_scroll_requests(scroll_requests, now);
            self.reconcile_scroll_offsets(now);
            if self.apply_scroll_operations(now) {
                self.apply_scroll_offsets(scale);
                self.refresh_geometry(root, viewport);
                self.reconcile_scroll_offsets(now);
            }
        }
        if self.apply_scroll_offsets(scale)
            && let Some(root) = self.reconciler.root()
        {
            self.refresh_geometry(root, viewport);
        }
        let (focus, bring) = self.settle_lazy_viewports(viewport, scale, now, &mut lazy_rounds);
        focus_requests.extend(focus);
        bring_requests.extend(bring);
        self.animating |= self.reconciler.refresh_intrinsic_transitions();
        self.reconciler.refresh_popup_anchors();
        let previous_routing = self.route_key();
        let focus_moved = self.settle_focus(focus_requests);
        if self.pan.as_ref().is_some_and(|pan| !self.pan_is_live(pan)) {
            self.cancel_pan(now);
        }
        let content_changed = self.reconciler.sync_editors(self.router.focused());
        if previous_routing != self.route_key() {
            self.routing_changed = true;
        }
        if let Some(root) = self.reconciler.root() {
            if content_changed.needs_layout() {
                self.engine.solve(
                    &mut self.reconciler,
                    root,
                    Constraints::loose(viewport.size),
                );
                self.reconcile_scroll_offsets(now);
            }
            let mut revealed = false;
            if focus_moved
                && let Some(focused) = self.router.focused()
                && let Some(rect) =
                    LayoutStore::geometry(&self.reconciler, focused).map(|view| view.rect)
            {
                revealed |= self.reveal_rect(
                    focused,
                    rect,
                    ui_core::input::scroll::ScrollBehavior::Instant,
                    FOCUS_RING_PAD,
                );
            }
            revealed |= self.apply_bring_requests(bring_requests);
            if revealed {
                self.geometry_pending = true;
                self.engine.open_geometry_demand();
            }
            let motion = self.anim.motion();
            self.reconciler.advance_indications(now, |node| {
                crate::scroll::motion_preference(node, self.style_env.as_deref(), motion)
            });
        }
        if self.reconciler.root().is_none() {
            self.apply_scroll_operations(now);
            let motion = self.anim.motion();
            self.reconciler.advance_indications(now, |node| {
                crate::scroll::motion_preference(node, self.style_env.as_deref(), motion)
            });
        }
        self.settle_lazy_reveals(viewport, scale, now, &mut lazy_rounds);
        self.refresh_editor_geometry();
        self.validate_editor_selection(now);
        self.update_editor_viewports(scale);
        if self.advance_editor_selection(now, scale) {
            self.reconciler.sync_editors(self.router.focused());
            self.refresh_editor_geometry();
            self.update_editor_viewports(scale);
        }
        while self.reveal_editor_caret(scale) {
            self.apply_scroll_offsets(scale);
            if let Some(root) = self.reconciler.root() {
                self.refresh_geometry(root, viewport);
            }
            self.settle_lazy_reveals(viewport, scale, now, &mut lazy_rounds);
            self.refresh_editor_geometry();
            self.validate_editor_selection(now);
            self.update_editor_viewports(scale);
        }
        if self.editor_scrollbar.as_ref().is_some_and(|drag| {
            !self.reconciler.input_allows(drag.node)
                || self
                    .reconciler
                    .editor(drag.node)
                    .is_none_or(|editor| !editor.same_binding(&drag.editor))
                || !self
                    .editor_scrollbars(drag.node)
                    .iter()
                    .any(|bar| bar.axis == drag.axis)
        }) {
            self.editor_scrollbar = None;
        }
        self.update_ime(scale);
        self.editor_versions = self
            .reconciler
            .nodes()
            .filter_map(|node| {
                self.reconciler.editor(node.id).map(|editor| {
                    let version = editor.version();
                    (editor, version)
                })
            })
            .collect();
        self.update_cursor();
        self.reconciler.notify_unavailable_popups();
        self.animating |= self.reconciler.has_component_motion(&self.anim, now);
        self.reconciler.update_embedded_viewports(self.scale);
        if let Some(target) = self.router.focused_embedded_target() {
            target
                .0
                .set_accelerator_chords(&self.router.shortcut_chords(&self.reconciler));
        }
    }

    fn settle_lazy_reveals(&mut self, viewport: Rect, scale: f32, now: f64, remaining: &mut usize) {
        if !self.reconciler.has_lazy_viewports() {
            return;
        }
        loop {
            if self.apply_scroll_offsets(scale)
                && let Some(root) = self.reconciler.root()
            {
                self.refresh_geometry(root, viewport);
            }
            let (focus, bring) = self.settle_lazy_viewports(viewport, scale, now, remaining);
            if focus.is_empty() && bring.is_empty() {
                return;
            }
            let previous_routing = self.route_key();
            let focus_moved = self.settle_focus(focus);
            self.routing_changed |= previous_routing != self.route_key();
            let content_changed = self.reconciler.sync_editors(self.router.focused());
            if content_changed.needs_layout()
                && let Some(root) = self.reconciler.root()
            {
                self.engine.solve(
                    &mut self.reconciler,
                    root,
                    Constraints::loose(viewport.size),
                );
                self.reconcile_scroll_offsets(now);
            }
            let mut revealed = false;
            if focus_moved
                && let Some(focused) = self.router.focused()
                && let Some(rectangle) =
                    LayoutStore::geometry(&self.reconciler, focused).map(|view| view.rect)
            {
                revealed |= self.reveal_rect(
                    focused,
                    rectangle,
                    ui_core::input::scroll::ScrollBehavior::Instant,
                    FOCUS_RING_PAD,
                );
            }
            revealed |= self.apply_bring_requests(bring);
            self.geometry_pending |= revealed;
            if revealed {
                self.engine.open_geometry_demand();
            }
        }
    }

    fn settle_lazy_viewports(
        &mut self,
        viewport: Rect,
        scale: f32,
        now: f64,
        remaining: &mut usize,
    ) -> (Vec<Id>, Vec<Id>) {
        let mut focus = Vec::new();
        let mut bring = Vec::new();
        if !self.reconciler.has_lazy_viewports() {
            return (focus, bring);
        }
        loop {
            self.reconciler.set_virtual_pins(
                self.router
                    .focused()
                    .into_iter()
                    .chain(self.router.captured())
                    .chain(self.router.native_drag_source())
                    .chain(self.router.selecting())
                    .chain(
                        self.editor_selection
                            .as_ref()
                            .map(|selection| selection.stamp.node),
                    ),
            );
            let measurement_changed;
            {
                let offsets = self.logical_scroll_offsets();
                let shifts = self.reconciler.measure_virtual_viewports(scale, &offsets);
                measurement_changed = !shifts.is_empty();
                if measurement_changed {
                    self.engine.open_geometry_demand();
                }
                for (node, delta) in shifts {
                    let Some(node) = self.reconciler.node(node) else {
                        continue;
                    };
                    let route = node
                        .style
                        .as_ref()
                        .and_then(|style| style.node_id)
                        .unwrap_or(node.route);
                    self.scrolls.entry(route).or_default().rebase(
                        ui_core::input::scroll::ScrollOffset {
                            x: delta.x,
                            y: delta.y,
                        },
                    );
                }
                self.settle_collection_alignments(now);
                if self.apply_scroll_offsets(scale)
                    && let Some(root) = self.reconciler.root()
                {
                    self.refresh_geometry(root, viewport);
                }
            }
            let logical_offsets = self.logical_scroll_offsets();
            if self.scene_ready_with_offsets(&logical_offsets) {
                if measurement_changed {
                    continue;
                }
                return (focus, bring);
            }
            let routing = self.routing();
            let scroll_geometry = self.scroll_geometry();
            let editors = self
                .reconciler
                .editor_nodes()
                .iter()
                .filter_map(|id| {
                    let node = self.reconciler.node(*id)?;
                    self.reconciler.editor(*id).map(|editor| {
                        (
                            node.style
                                .as_ref()
                                .and_then(|style| style.node_id)
                                .unwrap_or(node.route),
                            editor.stamp(*id),
                        )
                    })
                })
                .collect();
            let mut cx = Cx::new(
                &mut self.anim,
                self.surface.frame(),
                viewport.size.w as u32,
                viewport.size.h as u32,
                now,
                0.0,
                scale,
                self.pointer,
            );
            cx.attach_signals(Rc::clone(&self.signals));
            cx.set_scrolls(scroll_geometry);
            cx.set_editors(editors, self.edit_results.clone());
            cx.route(routing);
            cx.attach_style_resolver(
                self.style_resolver
                    .clone()
                    .map(|resolver| resolver as Rc<dyn ui_core::style::StyleResolver>),
                self.style_env.clone(),
            );
            let exhausted = *remaining == 0;
            let realization = if exhausted {
                self.reconciler.fail_pending_viewports(
                    &mut cx,
                    scale,
                    &logical_offsets,
                    ui_core::ViewportBuildError::SettlementBudgetExceeded,
                )
            } else {
                self.reconciler
                    .realize_viewports(&mut cx, scale, &logical_offsets)
            };
            let changed = match realization {
                Ok(changed) => changed,
                Err(error) => {
                    log::error!("lazy viewport realization rejected: {error}");
                    return (focus, bring);
                }
            };
            if !changed {
                return (focus, bring);
            }
            self.engine.open_geometry_demand();
            if !exhausted {
                *remaining -= 1;
            }
            self.reconciler.publish_retained_resources(&cx);
            self.surface
                .retain_outgoing_resources(self.reconciler.retired_resources());
            self.surface.declare(&cx);
            self.output.extend_requests(cx.take_host_requests());
            focus.extend(cx.take_focus_requests());
            bring.extend(cx.take_bring_requests());
            let edits = cx.take_input_edits();
            let scrolls = cx.take_scroll_requests();
            drop(cx);
            self.apply_input_edits(edits);
            self.apply_scroll_requests(scrolls, now);
            self.apply_scroll_offsets(scale);
            if let Some(root) = self.reconciler.root() {
                if self.reconciler.has_pending_layout() {
                    self.engine.solve(
                        &mut self.reconciler,
                        root,
                        Constraints::loose(viewport.size),
                    );
                } else {
                    self.refresh_geometry(root, viewport);
                }
            }
            if exhausted {
                return (focus, bring);
            }
        }
    }

    fn update_indications(&mut self, now: f64) {
        self.surface
            .retain_outgoing_resources(self.reconciler.retired_resources());
        self.router.settle_interactions(&self.reconciler, now);
        let motion = self.anim.motion();
        self.reconciler.advance_indications(now, |node| {
            crate::scroll::motion_preference(node, self.style_env.as_deref(), motion)
        });
        self.refresh_editor_geometry();
        self.update_editor_viewports(self.scale);
        self.update_ime(self.scale);
        self.update_cursor();
    }

    pub(crate) fn produce_scene(
        &mut self,
        permit: crate::present::FramePermit,
        now: f64,
    ) -> Option<crate::present::FrameLease> {
        if !self.scene_ready() {
            return None;
        }
        self.panel_views.clear();
        let lease = permit.begin();
        let Some(((width, height), scale)) = self.committed_viewport else {
            return Some(lease);
        };
        let viewport = Rect::new(0.0, 0.0, width as f32, height as f32);
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] paints=1");
        }
        let panels: Vec<_> = self
            .reconciler
            .platform_panels()
            .iter()
            .filter(|panel| self.reconciler.panel_on_platform(panel.node))
            .cloned()
            .collect();
        let mut panel_lists = Vec::with_capacity(panels.len());
        self.surface
            .paint_with_compositions(|list, compositions, images| {
                ui_core::render::draw::paint_reconciler_with_images_and_compositions(
                    list,
                    compositions,
                    &self.reconciler,
                    viewport,
                    images,
                );
                for panel in &panels {
                    let surface = crate::window::snap_surface_rect(panel.rect, scale);
                    let canvas = Rect::new(0.0, 0.0, surface.size.w, surface.size.h);
                    let mut panel_list = ui_core::render::draw::DrawList::new(canvas);
                    let mut panel_compositions = ui_core::render::draw::CompositionList::default();
                    ui_core::render::draw::paint_reconciler_subtree_with_images_and_compositions(
                        &mut panel_list,
                        &mut panel_compositions,
                        &self.reconciler,
                        panel.node,
                        canvas,
                        surface.origin,
                        images,
                    );
                    panel_lists.push((panel.node, panel_list, panel_compositions));
                }
            });
        self.apply_editor_viewports();
        self.update_caret_blink(now);
        self.paint_editor_scrollbars();
        let text = self.surface.text();
        let mut text = text.borrow_mut();
        for (node, list, compositions) in panel_lists {
            let mut resolved = ui_core::render::draw::DrawList::new(list.canvas);
            text.resolve_into(&list, scale, &mut resolved);
            self.panel_views.push((node, resolved, compositions));
        }
        drop(text);
        self.canvases = self.surface.resolve(scale);
        self.surface.diff(viewport, |id| {
            self.reconciler.node(id).map(|node| node.route)
        });
        self.scene_pending = false;
        Some(lease)
    }

    fn update_caret_blink(&mut self, now: f64) {
        let Some(node) = self.router.focused() else {
            self.caret_blink = None;
            return;
        };
        if self.blocked || !self.native_focused {
            if let Some(text) = self.surface.text_primitive_mut(node) {
                text.caret = None;
            }
            self.caret_blink = None;
            return;
        }
        let Some(editor) = self.reconciler.editor(node) else {
            self.caret_blink = None;
            return;
        };
        if self
            .surface
            .text_primitive(node)
            .is_none_or(|text| text.caret.is_none())
        {
            self.caret_blink = None;
            return;
        }
        let version = editor.version();
        let previous = self
            .caret_blink
            .take()
            .filter(|blink| blink.node == node && blink.editor.same_binding(&editor));
        let digest = previous
            .as_ref()
            .filter(|blink| blink.version == version)
            .map_or_else(
                || {
                    editor.with(|editor| {
                        let mut digest = ui_core::foundation::collections::FastHasher::default();
                        editor.value().text.hash(&mut digest);
                        digest.finish()
                    })
                },
                |blink| blink.text_digest,
            );
        let reduced = self.reconciler.node(node).is_some_and(|node| {
            crate::scroll::motion_preference(node, self.style_env.as_deref(), self.anim.motion())
                .reduce
        });
        let eligible = self.router.selecting().is_none()
            && !reduced
            && editor.with(|editor| {
                editor.preedit().is_none() && editor.value().selection.is_collapsed()
            });
        let started = previous
            .filter(|blink| blink.text_digest == digest && blink.deadline.is_some() && eligible)
            .map_or(now, |blink| blink.started);
        let elapsed = (now - started).max(0.0);
        let phase = (elapsed / 0.5).floor();
        if eligible
            && phase % 2.0 >= 1.0
            && let Some(text) = self.surface.text_primitive_mut(node)
        {
            text.caret = None;
        }
        self.caret_blink = Some(CaretBlink {
            node,
            editor,
            version,
            text_digest: digest,
            started,
            deadline: eligible.then_some(started + (phase + 1.0) * 0.5),
        });
    }

    fn editor_scrollbars(&self, node: NodeId) -> Vec<ScrollbarGeometry> {
        let Some(viewport) = self.editor_offsets.get(&node) else {
            return Vec::new();
        };
        let Some(element) = self.reconciler.node(node) else {
            return Vec::new();
        };
        let Some(view) = LayoutStore::geometry(&self.reconciler, node) else {
            return Vec::new();
        };
        let bounds = element.visual_rect();
        let origin = Point::new(
            bounds.min_x() + view.used_inset.left,
            bounds.min_y() + view.used_inset.top,
        );
        let maximum = viewport.maximum - viewport.minimum;
        let horizontal = viewport.content_size.w > viewport.size.w;
        let offset = viewport.motion.offset;
        let thickness = 6.0_f32.min(viewport.size.w).min(viewport.size.h);
        let mut bars = Vec::with_capacity(2);
        if thickness <= 0.0 {
            return bars;
        }
        if maximum.y > 0.0 {
            let track = Rect::new(
                origin.x + viewport.size.w - thickness,
                origin.y,
                thickness,
                (viewport.size.h - if horizontal { thickness } else { 0.0 }).max(0.0),
            );
            bars.push(ScrollbarGeometry::new(
                ScrollAxis::Vertical,
                track,
                viewport.size.h,
                maximum.y,
                offset.y,
            ));
        }
        if horizontal && maximum.x > 0.0 {
            let track = Rect::new(
                origin.x,
                origin.y + viewport.size.h - thickness,
                (viewport.size.w - if maximum.y > 0.0 { thickness } else { 0.0 }).max(0.0),
                thickness,
            );
            bars.push(ScrollbarGeometry::new(
                ScrollAxis::Horizontal,
                track,
                viewport.size.w,
                maximum.x,
                offset.x,
            ));
        }
        bars
    }

    fn editor_scrollbar_at(&self, point: Point) -> Option<(NodeId, ScrollbarGeometry, Point)> {
        let mut current = ui_core::input::hit::hit_test_template(&self.reconciler, point);
        while let Some(node) = current {
            if self.editor_offsets.contains_key(&node) {
                let geometry = self.editor_geometry.get(&node)?;
                if !geometry.clip.contains(point) {
                    return None;
                }
                let local = geometry.transform.inverse()?.apply_point(point);
                return self
                    .editor_scrollbars(node)
                    .into_iter()
                    .find(|bar| bar.track.contains(local))
                    .map(|bar| (node, bar, local));
            }
            current = self.reconciler.visual_parent(node);
        }
        None
    }

    fn handle_editor_scrollbar(&mut self, event: &Event, now: f64) -> bool {
        if self.editor_scrollbar.as_ref().is_some_and(|drag| {
            !self.reconciler.input_allows(drag.node)
                || self
                    .reconciler
                    .editor(drag.node)
                    .is_none_or(|editor| !editor.same_binding(&drag.editor))
        }) {
            self.editor_scrollbar = None;
        }
        if let Event::PointerPressed {
            pos,
            button: ui_core::PointerButton::Primary,
        } = event
        {
            self.editor_scrollbar = None;
            let Some((node, bar, local)) = self.editor_scrollbar_at(*pos) else {
                return false;
            };
            let Some(editor) = self.reconciler.editor(node) else {
                return false;
            };
            self.cancel_editor_selection(now);
            self.cancel_pan(now);
            self.router.cancel_press(&self.reconciler, now);
            self.routing_changed = true;
            let thumb_length = bar
                .axis
                .coordinate(Point::new(bar.thumb.size.w, bar.thumb.size.h));
            let grab = if bar.thumb.contains(local) {
                bar.axis.coordinate(local - bar.thumb.origin)
            } else {
                thumb_length * 0.5
            };
            self.editor_scrollbar = Some(EditorScrollbarDrag {
                node,
                editor,
                axis: bar.axis,
                grab,
            });
        }
        let Some(drag) = &self.editor_scrollbar else {
            return false;
        };
        let (point, released) = match event {
            Event::PointerPressed {
                pos,
                button: ui_core::PointerButton::Primary,
            }
            | Event::PointerMoved { pos } => (*pos, false),
            Event::PointerReleased {
                pos,
                button: ui_core::PointerButton::Primary,
            } => (*pos, true),
            _ => return false,
        };
        let node = drag.node;
        let bar = self
            .editor_scrollbars(node)
            .into_iter()
            .find(|bar| bar.axis == drag.axis);
        if let Some(bar) = bar
            && let Some(geometry) = self.editor_geometry.get(&node)
            && let Some(inverse) = geometry.transform.inverse()
            && point.x.is_finite()
            && point.y.is_finite()
        {
            let target = bar.offset_at(inverse.apply_point(point), drag.grab);
            if let Some(viewport) = self.editor_offsets.get_mut(&node) {
                let mut offset = viewport.offset();
                match bar.axis {
                    ScrollAxis::Horizontal => offset.x = viewport.minimum.x + target,
                    ScrollAxis::Vertical => offset.y = viewport.minimum.y + target,
                }
                self.geometry_pending |=
                    offset != viewport.offset() || viewport.motion.is_animating();
                viewport.jump(offset);
            }
        }
        self.pointer = Some(point);
        if released {
            self.editor_scrollbar = None
        }
        true
    }

    fn paint_editor_scrollbars(&mut self) {
        let nodes: Vec<_> = self.editor_offsets.keys().copied().collect();
        for node in nodes {
            let Some(text) = self.surface.text_primitive(node) else {
                continue;
            };
            let ink = text.ink;
            let decorations: Vec<_> = self
                .editor_scrollbars(node)
                .into_iter()
                .map(|bar| ui_core::render::draw::RectPrim {
                    rect: bar.thumb,
                    radius: ui_core::Corners::all(3.0),
                    fill: ui_core::Color {
                        a: ink.a * 0.45,
                        ..ink
                    },
                    gradient: None,
                    border: None,
                    border_gradient: None,
                    notch: None,
                })
                .collect();
            self.surface.decorate_text(node, &decorations);
        }
    }

    fn refresh_editor_geometry(&mut self) {
        self.editor_geometry.clear();
        for node in self.reconciler.nodes() {
            if self.reconciler.editor(node.id).is_none() {
                continue;
            }
            let Some(text) = node.editor_geometry() else {
                continue;
            };
            let Some((transform, outer_clip)) =
                ui_core::render::transform::template_geometry(&self.reconciler, node.id)
            else {
                continue;
            };
            let Some(view) = LayoutStore::geometry(&self.reconciler, node.id) else {
                continue;
            };
            let inset = view.used_inset;
            let bounds = node.visual_rect();
            let content = Rect::new(
                text.origin.x,
                text.origin.y,
                (bounds.size.w - inset.left - inset.right).max(0.0),
                (bounds.size.h - inset.top - inset.bottom).max(0.0),
            );
            let clip = outer_clip
                .intersection(transform.apply_rect(content))
                .unwrap_or(Rect::ZERO);
            self.editor_geometry.insert(
                node.id,
                EditorGeometry {
                    text,
                    transform,
                    clip,
                },
            );
        }
    }

    fn apply_editor_viewports(&mut self) {
        for (node, viewport) in &self.editor_offsets {
            self.surface.shift_editor_text(*node, viewport.offset());
        }
    }

    fn update_editor_viewports(&mut self, scale: f32) {
        self.editor_offsets.retain(|node, viewport| {
            self.reconciler
                .editor(*node)
                .is_some_and(|editor| editor.same_binding(&viewport.editor))
        });
        for node in self.reconciler.nodes() {
            let Some(editor) = self.reconciler.editor(node.id) else {
                continue;
            };
            let Some(geometry) = self.editor_geometry.get_mut(&node.id) else {
                continue;
            };
            let text = &mut geometry.text;
            let width = text.max_width.max(0.0);
            let height = LayoutStore::geometry(&self.reconciler, node.id)
                .map_or(text.height, |view| {
                    (view.rect.size.h - view.used_inset.top - view.used_inset.bottom).max(0.0)
                });
            let caret = editor.display().caret();
            let Some(rect) = self
                .surface
                .text()
                .borrow_mut()
                .caret_rect(&*text, caret, scale)
            else {
                continue;
            };
            let layout = text.layout.clone().unwrap_or_else(|| {
                self.surface
                    .text()
                    .borrow_mut()
                    .layout(&text.block, text.max_width)
            });
            let left = text.origin.x;
            let margin = rect.size.w * 0.5;
            let empty =
                editor.with(|editor| editor.value().text.is_empty() && editor.preedit().is_none());
            let start = rect.min_x() - left;
            let end = rect.max_x() - left;
            let maximum = (layout.width + margin - width).max(0.0);
            let viewport = self
                .editor_offsets
                .entry(node.id)
                .or_insert_with(|| EditorViewport {
                    editor: editor.clone(),
                    motion: ScrollState::default(),
                    vertical: None,
                    minimum: Point::new(-margin, 0.0),
                    maximum: Point::ZERO,
                    version: editor.version(),
                    configuration: editor.configuration(),
                    focused: false,
                    reveal: false,
                    reveal_requested: false,
                    size: Size::ZERO,
                    content_size: Size::ZERO,
                });
            let focused = editor.focused() && self.native_focused && !self.blocked;
            let reconfigured = viewport.configuration != editor.configuration();
            if reconfigured {
                viewport.vertical = None;
                viewport.motion.clear_feedback(true, true);
            }
            viewport.reveal = focused
                && (std::mem::take(&mut viewport.reveal_requested)
                    || reconfigured
                    || viewport.version != editor.version()
                    || !viewport.focused
                    || viewport.size.w != width
                    || viewport.size.h != height);
            viewport.version = editor.version();
            viewport.configuration = editor.configuration();
            viewport.focused = focused;
            if !editor.focused() || !editor.multiline() {
                viewport.vertical = None;
            }
            let mut offset = if reconfigured {
                Point::new(-margin, 0.0)
            } else {
                viewport.offset()
            };
            if empty || layout.width + rect.size.w <= width {
                offset.x = -margin;
            }
            offset.x = offset.x.clamp(-margin, maximum);
            let selecting = self
                .editor_selection
                .as_ref()
                .is_some_and(|selection| selection.stamp.node == node.id);
            if viewport.reveal && !selecting {
                if start < offset.x {
                    offset.x = start;
                } else if end > offset.x + width {
                    offset.x = end - width;
                }
            }
            offset.x = offset.x.clamp(-margin, maximum);
            let maximum_y = (layout.height - height).max(0.0);
            let start_y = rect.min_y() - text.origin.y;
            let end_y = rect.max_y() - text.origin.y;
            if empty {
                offset.y = 0.0;
            }
            offset.y = offset.y.clamp(0.0, maximum_y);
            if viewport.reveal && !selecting {
                if start_y < offset.y {
                    offset.y = start_y;
                } else if end_y > offset.y + height {
                    offset.y = end_y - height;
                }
            }
            offset.y = offset.y.clamp(0.0, maximum_y);
            viewport.minimum = Point::new(-margin, 0.0);
            viewport.maximum = if empty {
                viewport.minimum
            } else {
                Point::new(
                    if layout.width + rect.size.w <= width {
                        -margin
                    } else {
                        maximum
                    },
                    maximum_y,
                )
            };
            viewport.size = Size::new(width, height);
            viewport.content_size = if empty {
                Size::ZERO
            } else {
                Size::new(layout.width, layout.height)
            };
            if viewport.reveal && !selecting || empty || reconfigured {
                viewport.jump(offset);
            }
            viewport.motion.constrain(
                ui_core::input::scroll::ScrollOffset {
                    x: viewport.maximum.x - viewport.minimum.x,
                    y: viewport.maximum.y - viewport.minimum.y,
                },
                self.now,
            );
            let offset = viewport.offset();
            text.origin = text.origin - offset;
        }
    }

    fn refresh_text_session(&mut self) {
        let focused = self
            .router
            .focused()
            .filter(|_| self.native_focused && !self.blocked);
        let editor = focused.and_then(|node| {
            self.reconciler
                .editor(node)
                .filter(|editor| !editor.read_only() && self.reconciler.input_allows(node))
                .map(|editor| {
                    let revision = (
                        editor.with(|editor| editor.ime_reset_revision()),
                        editor.configuration(),
                    );
                    (node, editor, revision)
                })
        });
        let binding = editor
            .map(|(node, editor, revision)| ImeOwner::Editor {
                node,
                editor,
                revision,
            })
            .or_else(|| {
                focused.and_then(|node| {
                    self.reconciler
                        .embedded_target(node)
                        .filter(|target| target.0.ime().is_some())
                        .cloned()
                        .map(|target| ImeOwner::Embedded { node, target })
                })
            });
        let unchanged = match (&self.ime_binding, &binding) {
            (
                Some(ImeOwner::Editor {
                    node: old_node,
                    editor: old_editor,
                    revision: old_revision,
                }),
                Some(ImeOwner::Editor {
                    node,
                    editor,
                    revision,
                }),
            ) => old_node == node && old_editor.same_binding(editor) && old_revision == revision,
            (
                Some(ImeOwner::Embedded {
                    node: old_node,
                    target: old_target,
                }),
                Some(ImeOwner::Embedded { node, target }),
            ) => old_node == node && old_target == target,
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            self.ime_reset_generation += 1;
            self.text_session = binding
                .as_ref()
                .map(|_| ui_core::input::ime::TextSessionId::new());
            self.ime = crate::present::ImeState {
                reset_generation: self.ime_reset_generation,
                ..Default::default()
            };
        }
        self.ime_binding = binding;
    }

    fn editor_caret_rect(&self, node: NodeId, scale: f32) -> Option<Rect> {
        let editor = self.reconciler.editor(node)?;
        let geometry = self.editor_geometry.get(&node)?;
        self.surface
            .text()
            .borrow_mut()
            .caret_rect(&geometry.text, editor.display().caret(), scale)
            .map(|rectangle| geometry.transform.apply_rect(rectangle))
    }

    fn reveal_editor_caret(&mut self, scale: f32) -> bool {
        self.refresh_text_session();
        let Some(ImeOwner::Editor { node, .. }) = self.ime_binding.as_ref() else {
            return false;
        };
        let node = *node;
        if self.editor_selection.is_some()
            || !self
                .editor_offsets
                .get(&node)
                .is_some_and(|viewport| viewport.reveal)
        {
            return false;
        }
        let Some(rectangle) = self.editor_caret_rect(node, scale) else {
            return false;
        };
        self.reveal_rect(
            node,
            rectangle,
            ui_core::input::scroll::ScrollBehavior::Instant,
            0.0,
        )
    }

    fn update_ime(&mut self, scale: f32) {
        self.refresh_text_session();
        self.ime = crate::present::ImeState {
            reset_generation: self.ime_reset_generation,
            ..Default::default()
        };
        if let Some(ImeOwner::Editor { node, .. }) = self.ime_binding.as_ref() {
            let node = *node;
            let Some(editor) = self
                .reconciler
                .editor(node)
                .filter(|editor| !editor.read_only())
            else {
                return;
            };
            let Some(rect) = self.editor_caret_rect(node, scale) else {
                return;
            };
            self.ime = crate::present::ImeState {
                reset_generation: self.ime_reset_generation,
                session: self.text_session,
                enabled: true,
                cursor: Some(rect),
                hidden: editor.obscured(),
                sensitive: editor.sensitive(),
                purpose: editor.purpose(),
                surrounding: (!editor.sensitive()).then(|| {
                    editor.with(|editor| {
                        let value = editor.value();
                        crate::present::surrounding_window(
                            &value.text,
                            value.selection.caret.offset,
                            value.selection.anchor.offset,
                        )
                    })
                }),
            };
            return;
        }
        let Some((node, target)) = self.ime_binding.as_ref().and_then(|owner| match owner {
            ImeOwner::Editor { .. } => None,
            ImeOwner::Embedded { node, target } => Some((*node, target.clone())),
        }) else {
            return;
        };
        let Some(ime) = target.0.ime() else {
            return;
        };
        let Some((transform, _)) =
            ui_core::render::transform::template_geometry(&self.reconciler, node)
        else {
            return;
        };
        let Some(origin) = self
            .reconciler
            .node(node)
            .map(|node| node.visual_rect().origin)
        else {
            return;
        };
        let Some(bounds) = ui_core::render::transform::template_bounds(&self.reconciler, node)
        else {
            return;
        };
        let local = Rect::new(
            origin.x + ime.cursor.origin.x,
            origin.y + ime.cursor.origin.y,
            ime.cursor.size.w,
            ime.cursor.size.h,
        );
        let Some(cursor) = transform.apply_rect(local).intersection(bounds) else {
            return;
        };
        self.ime = crate::present::ImeState {
            reset_generation: self.ime_reset_generation,
            session: self.text_session,
            enabled: true,
            cursor: Some(cursor),
            purpose: ime.purpose,
            sensitive: ime.purpose.sensitive(),
            surrounding: ime.surrounding,
            ..Default::default()
        };
    }

    fn apply_input_edits(&mut self, edits: Vec<ui_core::cx::InputEdit>) {
        use ui_core::input::edit::{InputEditResult, InputEditStatus};
        for edit in edits {
            let status = match LayoutStore::find_by_id(&self.reconciler, edit.owner)
                .and_then(|node| self.reconciler.editor(node).map(|editor| (node, editor)))
            {
                None => InputEditStatus::InvalidTarget,
                Some((node, editor)) => {
                    if !edit.detached && self.router.focused() != Some(node) {
                        InputEditStatus::InvalidTarget
                    } else if edit
                        .expected
                        .as_ref()
                        .is_none_or(|stamp| *stamp != editor.stamp(node))
                    {
                        InputEditStatus::Superseded
                    } else {
                        let selection = if edit.detached {
                            editor.with(|editor| {
                                let value = editor.value();
                                let start =
                                    ui_core::text::text_input::clamp(&value.text, edit.range.start);
                                let end =
                                    ui_core::text::text_input::clamp(&value.text, edit.range.end);
                                let (start, end) = (start.min(end), start.max(end));
                                let rebase = |position: ui_core::TextPosition| {
                                    let offset = if position.offset < start {
                                        position.offset
                                    } else if position.offset >= end {
                                        start + edit.text.len() + position.offset - end
                                    } else {
                                        start + edit.text.len()
                                    };
                                    ui_core::TextPosition::new(offset, position.affinity)
                                };
                                ui_core::TextSelection::new(
                                    rebase(value.selection.anchor),
                                    rebase(value.selection.caret),
                                )
                            })
                        } else {
                            edit.selection.map_or(
                                ui_core::TextSelection::collapsed(edit.caret),
                                |(anchor, caret)| ui_core::TextSelection::new(anchor, caret),
                            )
                        };
                        let outcome = editor.replace(edit.range, &edit.text, Some(selection));
                        if outcome.rejected {
                            InputEditStatus::Rejected
                        } else if outcome.changed {
                            InputEditStatus::Applied
                        } else {
                            InputEditStatus::Unchanged
                        }
                    }
                }
            };
            self.edit_results.push(InputEditResult {
                owner: edit.owner,
                status,
            });
            self.input_pending = true;
        }
    }

    /// Present the frame [`build`](Self::build) made, then record what the target holds.
    pub fn present(&mut self, target: &mut dyn SceneTarget) -> Result<PresentStats, String> {
        let result = self.surface.present(target, &self.canvases)?;
        self.canvases.clear();
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] presents=1");
        }
        Ok(result)
    }

    /// Rasterize the frame [`build`](Self::build) made into a presenter with no renderer.
    pub fn present_cpu(
        &mut self,
        renderer: &mut ui_paint::CpuRenderer,
        target: &mut dyn PresentTarget,
        scale: f32,
    ) -> Result<(), String> {
        self.surface
            .present_cpu(renderer, target, &self.canvases, scale)?;
        self.canvases.clear();
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] presents=1");
        }
        Ok(())
    }

    /// A built frame with nothing to show: the build still closes its pictures.
    pub fn skip(&mut self) {
        self.canvases.clear();
        self.surface.skip();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::{Interactive, Keyed, NodeElement, ParentElement, Styled};

    use ui_core::view::View;
    use ui_core::{CursorShape, Event, Id, Key, LayoutEngine, Point};

    use super::TemplateFrame;
    use crate::style_pass::{CssStyleResolver, root_style_env};
    use crate::text_pass::TextPass;

    fn lane(sheet: &str) -> TemplateFrame {
        let mut lane = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let styles = ui_css::StyleEnv::parse(sheet).expect("the test sheet is in the subset");
        lane.set_style_pass(
            Some(Rc::new(CssStyleResolver::new())),
            Some(root_style_env(None, Some(&styles))),
        );
        lane
    }

    #[test]
    fn an_unhandled_arrow_scrolls_the_focused_scroll_chain() {
        use ui_core::layout::{Clip, Overflow};
        use ui_core::view::{FocusScope, InitialFocus};
        use ui_core::{Focusability, Sense};

        let mut frame = lane("");
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((200, 100), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        View::column()
                            .node_id(Id::str("scroller"))
                            .width(200.0)
                            .height(100.0)
                            .clip(Clip {
                                x: Overflow::Hidden,
                                y: Overflow::Scroll,
                            })
                            .sense(Sense::SCROLL_OWNED)
                            .child(
                                FocusScope::new().initial_focus(InitialFocus::First).child(
                                    View::column().child(
                                        ui_core::div()
                                            .width(200.0)
                                            .height(40.0)
                                            .focusability(Focusability::Sequential),
                                    ),
                                ),
                            )
                            .child(ui_core::div().width(200.0).height(460.0)),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        let focused = frame
            .router
            .focused()
            .expect("the scroller child is focused");
        let scroller = ui_core::layout::engine::LayoutStore::find_by_id(
            &frame.reconciler,
            Id::str("scroller"),
        )
        .expect("the scroller is laid out");
        assert!(frame.owns_scroll(scroller), "the test node owns its scroll");
        assert!(
            frame
                .scroll_range(scroller)
                .is_some_and(|(_, extent, viewport)| extent.h > viewport.h),
            "the test content must overflow its viewport"
        );
        assert!(frame.handle(&Event::KeyPressed { key: Key::Down }));
        assert_eq!(
            frame.scrolls[&Id::str("scroller")].offset.y,
            40.0,
            "an unhandled arrow moves the nearest engine-owned scroller"
        );
        assert_eq!(
            frame.router.focused(),
            Some(focused),
            "scrolling does not move keyboard focus"
        );
        assert!(frame.handle(&Event::KeyPressed { key: Key::Up }));
        assert_eq!(frame.scrolls[&Id::str("scroller")].offset.y, 0.0);
    }

    #[test]
    fn tab_to_a_realized_offscreen_row_scrolls_it_into_view() {
        use ui_core::layout::{Clip, Overflow};
        use ui_core::view::{FocusScope, InitialFocus};
        use ui_core::{Focusability, Sense};

        let mut frame = lane("");
        let row = |index: usize| {
            ui_core::div()
                .node_id(Id::of(("reveal-row", index)))
                .width(200.0)
                .height(40.0)
                .focusability(Focusability::Sequential)
        };
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((200, 100), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        View::column()
                            .node_id(Id::str("scroller"))
                            .width(200.0)
                            .height(100.0)
                            .clip(Clip {
                                x: Overflow::Hidden,
                                y: Overflow::Scroll,
                            })
                            .sense(Sense::SCROLL_OWNED)
                            .child(
                                FocusScope::new().initial_focus(InitialFocus::First).child(
                                    View::column()
                                        .child(row(0))
                                        .child(row(1))
                                        .child(row(2))
                                        .child(row(3)),
                                ),
                            ),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        assert_eq!(
            frame.router.focused(),
            Some(
                ui_core::layout::engine::LayoutStore::find_by_id(
                    &frame.reconciler,
                    Id::of(("reveal-row", 0usize))
                )
                .expect("the first row is laid out")
            )
        );
        assert!(frame.handle(&Event::KeyPressed { key: Key::Tab }));
        build(&mut frame, 0.1);
        assert_eq!(
            frame
                .scrolls
                .get(&Id::str("scroller"))
                .map_or(0.0, |state| state.offset.y),
            0.0,
            "a row already inside the viewport does not scroll"
        );
        assert!(frame.handle(&Event::KeyPressed { key: Key::Tab }));
        build(&mut frame, 0.2);
        assert_eq!(
            frame
                .scrolls
                .get(&Id::str("scroller"))
                .map_or(0.0, |state| state.offset.y),
            24.0,
            "a realized row past the viewport edge is revealed with ring padding"
        );
    }

    #[test]
    fn down_leaves_a_single_line_editor_for_the_next_focus_target() {
        use ui_core::view::{FocusScope, InitialFocus};
        use ui_core::{ElementRef, TextInput};

        let mut frame = lane("");
        let first = ElementRef::new();
        let second = ElementRef::new();
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((240, 160), 1.0, time, 0.0, None, |_| {
                View::column()
                    .gap(8.0)
                    .child(
                        FocusScope::new().initial_focus(InitialFocus::First).child(
                            TextInput::new()
                                .bind(&first)
                                .text_value("a")
                                .width(200.0)
                                .height(30.0),
                        ),
                    )
                    .child(
                        TextInput::new()
                            .bind(&second)
                            .text_value("b")
                            .width(200.0)
                            .height(30.0),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        let first_id = frame.reconciler.resolve(&first).expect("the first field");
        let second_id = frame.reconciler.resolve(&second).expect("the second field");
        assert_eq!(frame.router.focused(), Some(first_id));
        assert!(frame.handle(&Event::KeyPressed { key: Key::Down }));
        assert_eq!(
            frame.router.focused(),
            Some(second_id),
            "Down leaves a single-line field instead of being consumed"
        );
    }

    #[test]
    fn keyword_height_transition_reflows_siblings_reverses_and_lands_on_auto() {
        use ui_core::layout::engine::LayoutStore;
        let mut frame = lane(
            ".panel { height: 0px; min-height: 0; overflow: hidden; interpolate-size: allow-keywords; transition: height 1s linear; } .panel.open { height: auto; } .content { flex-shrink: 0; }",
        );
        let opened = ui_core::Signal::new(frame.signals(), Id::str("opened"), || false);
        let height = ui_core::Signal::new(frame.signals(), Id::str("content-height"), || 100.0);
        let panel = ui_core::ElementRef::new();
        let tail = ui_core::ElementRef::new();
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((300, 400), 1.0, time, 0.0, None, |_| {
                let mut content = View::column()
                    .class("panel")
                    .bind(&panel)
                    .child(View::column().class("content").height(height.get()));
                if opened.get() {
                    content = content.class("open");
                }
                View::column()
                    .child(content)
                    .child(View::column().height(10.0).bind(&tail))
                    .into()
            });
        };
        let geometry = |frame: &TemplateFrame| {
            let panel = frame.reconciler.resolve(&panel).unwrap();
            let tail = frame.reconciler.resolve(&tail).unwrap();
            (
                frame.reconciler.view(panel).unwrap().rect.size.h,
                frame.reconciler.view(tail).unwrap().rect.origin.y,
            )
        };
        build(&mut frame, 0.0);
        assert_eq!(geometry(&frame), (0.0, 0.0));
        opened.set(true);
        build(&mut frame, 0.1);
        assert_eq!(
            geometry(&frame),
            (0.0, 0.0),
            "opening preserves the displayed origin"
        );
        build(&mut frame, 0.6);
        assert_eq!(
            geometry(&frame),
            (50.0, 50.0),
            "siblings follow the actual interpolated box"
        );
        opened.set(false);
        build(&mut frame, 0.6);
        assert_eq!(
            geometry(&frame),
            (50.0, 50.0),
            "reversal starts at the displayed size"
        );
        build(&mut frame, 1.1);
        assert_eq!(geometry(&frame), (25.0, 25.0));
        build(&mut frame, 1.7);
        assert_eq!(geometry(&frame), (0.0, 0.0));
        opened.set(true);
        build(&mut frame, 1.8);
        build(&mut frame, 2.3);
        assert_eq!(geometry(&frame), (50.0, 50.0));
        height.set(140.0);
        build(&mut frame, 2.3);
        build(&mut frame, 2.3);
        build(&mut frame, 2.8);
        assert_eq!(
            geometry(&frame),
            (95.0, 95.0),
            "content changes retarget from the displayed value"
        );
        build(&mut frame, 3.4);
        assert_eq!(geometry(&frame), (140.0, 140.0));
        height.set(160.0);
        build(&mut frame, 3.5);
        assert_eq!(
            geometry(&frame),
            (160.0, 160.0),
            "a settled auto box follows its content"
        );
        frame
            .anim
            .set_motion(ui_core::reactive::anim::MotionPreference::new(true, 1.0));
        opened.set(false);
        build(&mut frame, 3.6);
        assert_eq!(
            geometry(&frame),
            (0.0, 0.0),
            "reduced motion lands immediately"
        );
        assert!(!frame.animating, "settled geometry must let the host idle");
    }

    #[test]
    fn lazy_first_layout_preserves_scroll_requests_and_realizes_before_focus_settlement() {
        use ui_core::{
            LazyViewport, Rect, Size, ViewportBuildError, ViewportContent, ViewportSlot,
        };
        let mut frame = lane("");
        let builds = std::cell::Cell::new(0);
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |cx| {
            builds.set(builds.get() + 1);
            cx.set_scroll(Id::str("lazy"), 0.0, 400.0);
            cx.request_focus(Id::of(("item", 20usize)));
            LazyViewport::new(
                100usize,
                |count: &usize, snapshot: &ui_core::ViewportSnapshot| {
                    let axis =
                        ui_core::layout::virtual_axis::FixedAxis::new(*count, 20.0, 0.0, 0.0, 0.0)
                            .map_err(|_| ViewportBuildError::InvalidExtent)?;
                    let window = axis
                        .window(snapshot.applied_offset.y, snapshot.size.h, 0.0)
                        .map_err(|_| ViewportBuildError::InvalidExtent)?;
                    Ok(ViewportContent {
                        extent: Size::new(snapshot.size.w, axis.extent()),
                        slots: window
                            .realized
                            .map(|index| ViewportSlot {
                                identity: Id::of(index),
                                rectangle: Rect::new(
                                    0.0,
                                    index as f32 * 20.0,
                                    snapshot.size.w,
                                    20.0,
                                ),
                                content: ui_core::div()
                                    .node_id(Id::of(("item", index)))
                                    .focusability(ui_core::Focusability::Programmatic)
                                    .into(),
                            })
                            .collect(),
                    })
                },
            )
            .node_id(Id::str("lazy"))
            .width(100.0)
            .height(40.0)
            .on(ui_core::EventKind::Click, |_| {})
            .into()
        });
        let root = frame.reconciler.root().unwrap();
        let target = ui_core::layout::engine::LayoutStore::find_by_id(
            &frame.reconciler,
            Id::of(("item", 20usize)),
        )
        .unwrap();
        let rectangle = ui_core::layout::engine::LayoutStore::view(&frame.reconciler, target)
            .unwrap()
            .rect;
        assert_eq!(
            rectangle.origin.y,
            super::FOCUS_RING_PAD,
            "a first-build request must use the valid full extent and reserve the ring"
        );
        assert_eq!(
            frame.router.focused(),
            Some(target),
            "realization precedes focus pruning"
        );
        assert_eq!(frame.reconciler.root(), Some(root));
        assert_eq!(
            builds.get(),
            1,
            "the root FnOnce cannot be replayed during settlement"
        );
        assert_eq!(
            frame.surface.frame(),
            0,
            "input update does not produce a scene"
        );
        let applied = frame.scrolls[&Id::str("lazy")].offset.y;
        assert!(
            frame
                .reconciler
                .inspect()
                .scopes()
                .filter_map(|scope| scope.lazy_viewport())
                .any(|state| state.slot_count > 0
                    && state
                        .snapshot
                        .is_some_and(|snapshot| snapshot.applied_offset.y == applied))
        );
    }

    #[test]
    fn lazy_mount_reveal_realizes_the_final_window_in_the_same_update() {
        use ui_core::{Component, ComponentDefinition, Cx, LazyViewport, Rect, Size};
        use ui_core::{ViewportBuildError, ViewportContent, ViewportSlot, ViewportSnapshot};

        #[derive(PartialEq)]
        struct Row(usize);
        impl ComponentDefinition for Row {
            fn root_attributes(&self) -> ui_core::RootAttributes {
                ui_core::RootAttributes::default().node_id(Id::of(("reveal-row", self.0)))
            }
        }
        impl Component for Row {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                ui_core::div()
                    .width(100.0)
                    .height(20.0)
                    .node_id(Id::of(("reveal-row", self.0)))
            }
            fn on_mount(&self, cx: &mut Cx<'_>) {
                if self.0 == 3 {
                    cx.bring_into_view(Id::of(("reveal-row", 3usize)));
                }
            }
        }

        let mut frame = lane("");
        let builds = std::cell::Cell::new(0);
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |cx| {
            builds.set(builds.get() + 1);
            cx.bring_into_view(Id::of(("reveal-row", 2usize)));
            LazyViewport::new((), |_: &(), snapshot: &ViewportSnapshot| {
                let axis = ui_core::layout::virtual_axis::FixedAxis::new(100, 20.0, 0.0, 0.0, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                let window = axis
                    .window(snapshot.applied_offset.y, snapshot.size.h, 20.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                Ok(ViewportContent {
                    extent: Size::new(snapshot.size.w, axis.extent()),
                    slots: window
                        .realized
                        .map(|index| ViewportSlot {
                            identity: Id::of(index),
                            rectangle: Rect::new(0.0, index as f32 * 20.0, snapshot.size.w, 20.0),
                            content: Row(index).into(),
                        })
                        .collect(),
                })
            })
            .node_id(Id::str("reveal-lazy"))
            .width(100.0)
            .height(40.0)
            .into()
        });
        let state = frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        assert_eq!(frame.scrolls[&Id::str("reveal-lazy")].offset.y, 40.0);
        assert_eq!(
            state.snapshot.unwrap().applied_offset.y,
            40.0,
            "mount-time reveal must be realized before the update publishes geometry"
        );
        let row = ui_core::layout::engine::LayoutStore::find_by_id(
            &frame.reconciler,
            Id::of(("reveal-row", 3usize)),
        )
        .unwrap();
        let rectangle = ui_core::layout::engine::LayoutStore::view(&frame.reconciler, row)
            .unwrap()
            .rect;
        assert_eq!(rectangle.origin.y, 20.0);
        assert_eq!(builds.get(), 1);
        assert_eq!(frame.surface.frame(), 0);
    }

    #[test]
    fn lazy_editor_reveal_publishes_ime_from_the_final_window() {
        use ui_core::{LazyViewport, Rect, Size, ViewportBuildError, ViewportContent};
        use ui_core::{ViewportSlot, ViewportSnapshot};

        let mut frame = lane("");
        let builds = std::cell::Cell::new(0);
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |cx| {
            builds.set(builds.get() + 1);
            cx.request_focus(Id::str("lazy-editor"));
            LazyViewport::new((), |_: &(), snapshot: &ViewportSnapshot| {
                let axis = ui_core::layout::virtual_axis::FixedAxis::new(100, 80.0, 0.0, 0.0, 0.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                let window = axis
                    .window(snapshot.applied_offset.y, snapshot.size.h, 80.0)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?;
                Ok(ViewportContent {
                    extent: Size::new(snapshot.size.w, axis.extent()),
                    slots: window
                        .realized
                        .map(|index| ViewportSlot {
                            identity: Id::of(index),
                            rectangle: Rect::new(0.0, index as f32 * 80.0, snapshot.size.w, 80.0),
                            content: if index == 1 {
                                ui_core::TextInput::new()
                                    .node_id(Id::str("lazy-editor"))
                                    .multiline(true)
                                    .text_value("abc")
                                    .width(100.0)
                                    .height(80.0)
                                    .into()
                            } else {
                                ui_core::div().width(100.0).height(80.0).into()
                            },
                        })
                        .collect(),
                })
            })
            .node_id(Id::str("editor-lazy"))
            .width(100.0)
            .height(40.0)
            .into()
        });
        let state = frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        let offset = frame.scrolls[&Id::str("editor-lazy")].offset.y;
        assert_eq!(
            state.snapshot.unwrap().applied_offset.y,
            offset,
            "caret reveal must realize the window before IME state is published"
        );
        let owner = frame.router.focused().unwrap();
        let geometry = &frame.editor_geometry[&owner];
        let editor = frame.reconciler.editor(owner).unwrap();
        let expected = frame
            .surface
            .text()
            .borrow_mut()
            .caret_rect(&geometry.text, editor.display().caret(), 1.0)
            .map(|rectangle| geometry.transform.apply_rect(rectangle))
            .unwrap();
        let cursor = frame.ime_state().cursor.unwrap();
        assert_eq!(cursor, expected);
        assert!(
            cursor.min_y() >= 0.0 && cursor.max_y() <= 40.0,
            "{cursor:?}"
        );
        assert_eq!(builds.get(), 1);
        assert_eq!(frame.surface.frame(), 0);
    }

    #[test]
    fn lazy_production_refuses_stale_windows_and_keeps_the_scene_pending() {
        use ui_core::{LazyViewport, Rect, Size, ViewportContent, ViewportSnapshot};

        let mut frame = lane("");
        let content: View = LazyViewport::new((), |_: &(), _: &ViewportSnapshot| {
            Ok(ViewportContent {
                extent: Size::new(100.0, 2000.0),
                slots: Vec::new(),
            })
        })
        .node_id(Id::str("production-lazy"))
        .width(100.0)
        .height(40.0)
        .into();
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| content.clone());
        frame.apply_scroll_requests(
            vec![ui_core::cx::ScrollRequest {
                id: Id::str("production-lazy"),
                options: ui_core::input::scroll::ScrollToOptions {
                    x: Some(0.0),
                    y: Some(400.0),
                    behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                },
            }],
            0.0,
        );
        frame.apply_scroll_offsets(1.0);
        let root = frame.reconciler.root().unwrap();
        frame.engine.refresh_geometry(
            &mut frame.reconciler,
            root,
            Rect::new(0.0, 0.0, 100.0, 40.0),
        );
        drop(frame.produce_scene(crate::present::FramePermit::offscreen(), 0.0));
        assert_eq!(
            frame.surface.frame(),
            0,
            "a stale lazy window cannot be painted"
        );
        assert!(
            frame.surface.damage().is_none(),
            "refusal cannot compute scene damage"
        );
        assert!(frame.scene_pending(), "refusal must preserve scene demand");
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| content.clone());
        drop(frame.produce_scene(crate::present::FramePermit::offscreen(), 0.0));
        assert!(!frame.surface.damage().is_none());
        assert!(!frame.scene_pending());

        let failed: View = LazyViewport::new((), |_: &(), _: &ViewportSnapshot| {
            Err(ui_core::ViewportBuildError::InvalidExtent)
        })
        .width(100.0)
        .height(40.0)
        .into();
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| failed);
        assert!(
            frame.scene_ready(),
            "a current failed boundary permits a scene"
        );
        assert!(
            frame
                .produce_scene(crate::present::FramePermit::offscreen(), 0.0)
                .is_some()
        );
        let suspended: View = LazyViewport::new((), |_: &(), _: &ViewportSnapshot| {
            panic!("a suspended recipe cannot run")
        })
        .width(100.0)
        .height(0.0)
        .into();
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| suspended);
        assert!(frame.scene_ready(), "a suspended boundary permits a scene");
        assert!(
            frame
                .produce_scene(crate::present::FramePermit::offscreen(), 0.0)
                .is_some()
        );

        struct Target(usize);
        impl crate::present::SceneTarget for Target {
            fn acquire_frame(&mut self) -> Option<crate::present::FramePermit> {
                Some(crate::present::FramePermit::offscreen())
            }
            fn size(&self) -> (u32, u32) {
                (100, 40)
            }
            fn present_scene(
                &mut self,
                _: &ui_core::render::draw::DrawList,
                _: &crate::text_pass::TextPass,
                _: &ui_core::render::damage::Damage,
                _: &[crate::present::CanvasFrame],
            ) -> Result<crate::present::PresentStats, String> {
                self.0 += 1;
                Ok(crate::present::PresentStats::default())
            }
        }
        let mut runtime = crate::retained_runtime::RetainedRuntime::new(
            frame,
            crate::frame_clock::FrameClock::scripted(vec![0.0]),
            0.0,
            0,
        );
        runtime.build((100, 40), 1.0, None, None, |_| content);
        {
            let frame = runtime.frame_mut();
            frame
                .scrolls
                .entry(Id::str("production-lazy"))
                .or_default()
                .jump(ui_core::input::scroll::ScrollOffset { x: 0.0, y: 400.0 });
            frame.apply_scroll_offsets(1.0);
            let root = frame.reconciler.root().unwrap();
            frame.engine.refresh_geometry(
                &mut frame.reconciler,
                root,
                Rect::new(0.0, 0.0, 100.0, 40.0),
            );
            frame.invalidate_paint();
        }
        assert!(
            !runtime.frame_due(),
            "unready scene and damage alone cannot spin"
        );
        let mut target = Target(0);
        let outcome = runtime
            .frame_scene(&mut target, 1.0, None, |_| {
                panic!("no update was requested")
            })
            .unwrap();
        assert!(outcome.presented.is_none());
        assert_eq!(
            target.0, 0,
            "runtime cannot present the previous scene on refusal"
        );
        assert!(runtime.frame().scene_pending());
    }

    #[test]
    fn nested_lazy_realization_shares_one_update_budget_and_recovers_on_new_inputs() {
        use ui_core::{
            Cx, LazyViewport, Rect, Size, ViewportContent, ViewportSlot, ViewportSnapshot,
        };

        fn nested(depth: usize, calls: Rc<std::cell::Cell<usize>>) -> View {
            LazyViewport::new(depth, move |depth: &usize, snapshot: &ViewportSnapshot| {
                calls.set(calls.get() + 1);
                Ok(ViewportContent {
                    extent: snapshot.size,
                    slots: if *depth == 0 {
                        Vec::new()
                    } else {
                        vec![ViewportSlot {
                            identity: Id::str("nested-slot"),
                            rectangle: Rect::new(0.0, 0.0, 100.0, 40.0),
                            content: nested(depth - 1, Rc::clone(&calls)),
                        }]
                    },
                })
            })
            .width(100.0)
            .height(40.0)
            .into()
        }

        let mut frame = lane("");
        let calls = Rc::new(std::cell::Cell::new(0));
        let root_calls = std::cell::Cell::new(0);
        let root = nested(12, Rc::clone(&calls));
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_: &mut Cx<'_>| {
            root_calls.set(root_calls.get() + 1);
            root.clone()
        });
        assert_eq!(
            calls.get(),
            8,
            "three settlement sites must share one recipe-batch budget"
        );
        assert!(
            frame
                .inspect()
                .scopes()
                .filter_map(|scope| scope.lazy_viewport())
                .any(|state| state.extent_state
                    == ui_core::ViewportExtentState::Failed(
                        ui_core::ViewportBuildError::SettlementBudgetExceeded
                    ))
        );
        assert!(!frame.has_pending_update());
        assert_eq!(root_calls.get(), 1);
        frame.update((100, 40), 1.0, 0.5, 0.5, None, |_| root.clone());
        assert_eq!(calls.get(), 8, "the same failed snapshot must not retry");
        frame.invalidate_build();
        frame.update((100, 40), 1.0, 1.0, 1.0, None, |_| {
            LazyViewport::new(0usize, |_: &usize, snapshot: &ViewportSnapshot| {
                Ok(ViewportContent {
                    extent: Size::new(snapshot.size.w, 0.0),
                    slots: Vec::new(),
                })
            })
            .width(100.0)
            .height(40.0)
            .into()
        });
        assert!(
            frame
                .inspect()
                .scopes()
                .filter_map(|scope| scope.lazy_viewport())
                .all(|state| state.extent_state == ui_core::ViewportExtentState::Valid)
        );
    }

    #[test]
    fn natural_virtual_measurements_preserve_the_visible_key_when_prior_rows_grow() {
        use ui_core::layout::{engine::LayoutStore, virtual_axis::IndexedAxis};
        use ui_core::{Rect, Size, ViewportBuildError, VirtualGeometry};
        #[derive(Clone)]
        struct Rows(IndexedAxis);
        impl VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
                Ok(Size::new(viewport.w, self.0.extent()))
            }
            fn window(
                &self,
                rectangle: Rect,
                overscan: f32,
            ) -> Result<Vec<Id>, ViewportBuildError> {
                Ok(self
                    .0
                    .window(rectangle.origin.y, rectangle.size.h, overscan)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, key: Id, viewport: Size) -> Option<Rect> {
                let index = (0..100usize).find(|index| Id::of(index) == key)?;
                let (top, height) = self.0.interval(index)?;
                Some(Rect::new(0.0, top, viewport.w, height))
            }
            fn natural_height(&self) -> bool {
                true
            }
            fn measured(
                &self,
                sizes: &[(Id, Size)],
                _: Size,
            ) -> Result<Option<Rc<dyn VirtualGeometry>>, ViewportBuildError> {
                let mut axis = self.0.clone();
                let mut changed = false;
                for (key, size) in sizes {
                    if size.h > 100.0 {
                        return Err(ViewportBuildError::InvalidSlotGeometry);
                    }
                    let Some(index) = (0..100usize).find(|index| Id::of(index) == *key) else {
                        continue;
                    };
                    if !axis.is_measured(index)
                        || axis
                            .interval(index)
                            .is_some_and(|(_, height)| (height - size.h).abs() > 0.01)
                    {
                        axis = axis
                            .measured(index, size.h)
                            .map_err(|_| ViewportBuildError::InvalidExtent)?;
                        changed = true;
                    }
                }
                Ok(changed.then(|| Rc::new(Self(axis)) as Rc<dyn VirtualGeometry>))
            }
        }
        let mut frame = lane("");
        let height = ui_core::Signal::new(frame.signals(), Id::str("measured-height"), || 20.0);
        let build_height = height.clone();
        let builds = Rc::new(std::cell::Cell::new(0));
        let observed_builds = builds.clone();
        let viewport = ui_core::VirtualViewport::new(
            Rc::new(Rows(
                IndexedAxis::estimated(100, 20.0, 0.0, 0.0, 0.0).unwrap(),
            )),
            Rc::new(move |key, _: ui_core::VirtualConstraints| {
                observed_builds.set(observed_builds.get() + 1);
                let height = build_height.clone();
                View::from(View::reactive(move |_| {
                    View::from(
                        ui_core::div()
                            .node_id(key)
                            .height(if key == Id::of(0usize) {
                                height.get()
                            } else {
                                20.0
                            }),
                    )
                }))
            }),
        )
        .pin(Id::of(0usize))
        .node_id(Id::str("measured-list"))
        .width(100.0)
        .height(40.0);
        let taller = View::from(viewport.clone().height(60.0));
        let narrower = View::from(viewport.clone().width(80.0).height(60.0));
        let repinned = View::from(viewport.clone().pin(Id::of(50usize)));
        let root = View::from(viewport);
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| root.clone());
        frame
            .scrolls
            .entry(Id::str("measured-list"))
            .or_default()
            .offset
            .y = 1600.0;
        frame.update((100, 40), 1.0, 1.0, 1.0, None, |_| root.clone());
        let visible = LayoutStore::find_by_id(&frame.reconciler, Id::of(80usize)).unwrap();
        let before = LayoutStore::geometry(&frame.reconciler, visible)
            .unwrap()
            .rect;
        assert_eq!(before.origin.y, 0.0);
        let before_builds = builds.get();
        height.set(60.0);
        frame.update((100, 40), 1.0, 2.0, 1.0, None, |_| root.clone());
        assert_eq!(
            builds.get(),
            before_builds,
            "natural height and origin feedback cannot rebuild retained content"
        );
        assert_eq!(
            frame.scrolls[&Id::str("measured-list")].offset.y,
            1640.0,
            "height feedback must rebase the existing scroll owner"
        );
        let visible = LayoutStore::find_by_id(&frame.reconciler, Id::of(80usize)).unwrap();
        assert_eq!(
            LayoutStore::geometry(&frame.reconciler, visible)
                .unwrap()
                .rect
                .origin
                .y,
            before.origin.y
        );
        assert!(
            frame.scene_ready(),
            "feedback must settle before production"
        );
        frame.update((100, 40), 1.0, 2.05, 0.05, None, |_| repinned.clone());
        assert_eq!(
            frame.scrolls[&Id::str("measured-list")].offset.y,
            1640.0,
            "pin-only declaration changes must retain the measured geometry"
        );
        frame.update((100, 60), 1.0, 2.1, 0.05, None, |_| taller.clone());
        assert_eq!(
            frame.scrolls[&Id::str("measured-list")].offset.y,
            1640.0,
            "viewport height changes must preserve measured rows"
        );
        frame.reconciler.invalidate_layout();
        frame.update((100, 60), 1.0, 2.2, 0.1, None, |_| taller.clone());
        assert_eq!(
            frame.scrolls[&Id::str("measured-list")].offset.y,
            1640.0,
            "metric invalidation must preserve the same anchor while rebuilding estimates"
        );
        frame.update((80, 60), 1.0, 2.3, 0.1, None, |_| narrower.clone());
        assert_eq!(
            frame.scrolls[&Id::str("measured-list")].offset.y,
            1640.0,
            "width invalidation must preserve the same anchor while remeasuring rows"
        );
        height.set(120.0);
        frame.update((100, 40), 1.0, 3.0, 1.0, None, |_| root.clone());
        let inspector = frame.inspect();
        let final_states: Vec<_> = inspector
            .scopes()
            .filter_map(|scope| scope.lazy_viewport())
            .collect();
        assert!(
            final_states.iter().all(|state| {
                state.extent_state
                    == ui_core::ViewportExtentState::Failed(ViewportBuildError::InvalidSlotGeometry)
                    && state.slot_count == 0
            }),
            "measurement failure must retire the invalid collection working set: {final_states:?}"
        );
        assert!(
            frame.scene_ready(),
            "a failed collection settles through the normal failure protocol"
        );
    }

    #[test]
    fn measured_key_alignment_converges_without_outliving_manual_scroll() {
        use ui_core::layout::{engine::LayoutStore, virtual_axis::IndexedAxis};
        use ui_core::{Rect, Size, ViewportBuildError, VirtualGeometry};
        #[derive(Clone)]
        struct Rows(IndexedAxis);
        impl VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, ViewportBuildError> {
                Ok(Size::new(viewport.w, self.0.extent()))
            }
            fn window(
                &self,
                rectangle: Rect,
                overscan: f32,
            ) -> Result<Vec<Id>, ViewportBuildError> {
                Ok(self
                    .0
                    .window(rectangle.origin.y, rectangle.size.h, overscan)
                    .map_err(|_| ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, key: Id, viewport: Size) -> Option<Rect> {
                let index = (0..100usize).find(|index| Id::of(index) == key)?;
                let (top, height) = self.0.interval(index)?;
                Some(Rect::new(0.0, top, viewport.w, height))
            }
            fn natural_height(&self) -> bool {
                true
            }
            fn measured(
                &self,
                sizes: &[(Id, Size)],
                _: Size,
            ) -> Result<Option<Rc<dyn VirtualGeometry>>, ViewportBuildError> {
                let mut axis = self.0.clone();
                let mut changed = false;
                for (key, size) in sizes {
                    if size.h > 100.0 {
                        return Err(ViewportBuildError::InvalidSlotGeometry);
                    }
                    let Some(index) = (0..100usize).find(|index| Id::of(index) == *key) else {
                        continue;
                    };
                    if !axis.is_measured(index)
                        || axis
                            .interval(index)
                            .is_some_and(|(_, height)| (height - size.h).abs() > 0.01)
                    {
                        axis = axis
                            .measured(index, size.h)
                            .map_err(|_| ViewportBuildError::InvalidExtent)?;
                        changed = true;
                    }
                }
                Ok(changed.then(|| Rc::new(Self(axis)) as Rc<dyn VirtualGeometry>))
            }
        }
        let reference = ui_core::ElementRef::new();
        let generation = ui_core::CollectionGeneration::new();
        let request = Rc::new(RefCell::new(None));
        let requested = request.clone();
        let bound = reference.clone();
        let requested_generation = generation.clone();
        let behavior = Rc::new(std::cell::Cell::new(
            ui_core::input::scroll::ScrollBehavior::Instant,
        ));
        let requested_behavior = behavior.clone();
        let far = View::from(
            ui_core::VirtualViewport::new(
                Rc::new(Rows(
                    IndexedAxis::estimated(100, 20.0, 0.0, 0.0, 0.0).unwrap(),
                )),
                Rc::new(|key, _: ui_core::VirtualConstraints| {
                    ui_core::div()
                        .node_id(key)
                        .height(if key == Id::of(80usize) { 60.0 } else { 20.0 })
                        .into()
                }),
            )
            .generation(generation)
            .bind(&reference)
            .node_id(Id::str("measured-far-list"))
            .width(100.0)
            .height(40.0)
            .on(ui_core::EventKind::Click, move |event| {
                *requested.borrow_mut() = Some(event.scroll_to_key(
                    &bound,
                    &requested_generation,
                    Id::of(80usize),
                    ui_core::input::scroll::ScrollAlignment::End,
                    requested_behavior.get(),
                ));
            }),
        );
        let mut distant = lane("");
        distant.update((100, 40), 1.0, 0.0, 0.0, None, |_| far.clone());
        for event in [
            ui_core::Event::PointerPressed {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
            ui_core::Event::PointerReleased {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
        ] {
            distant.handle_at(&event, 0.5);
        }
        distant.update((100, 40), 1.0, 1.0, 1.0, None, |_| far.clone());
        assert!(
            request
                .borrow()
                .as_ref()
                .unwrap()
                .try_result()
                .unwrap()
                .is_ok()
        );
        assert_eq!(
            distant.scrolls[&Id::str("measured-far-list")].offset.y,
            1620.0,
            "End alignment must converge after the far key's natural height is measured"
        );
        assert!(distant.scene_ready());
        drop(distant);
        behavior.set(ui_core::input::scroll::ScrollBehavior::Smooth);
        let mut smooth = lane("");
        smooth.update((100, 40), 1.0, 0.0, 0.0, None, |_| far.clone());
        for event in [
            ui_core::Event::PointerPressed {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
            ui_core::Event::PointerReleased {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
        ] {
            smooth.handle_at(&event, 0.5);
        }
        smooth.update((100, 40), 1.0, 1.0, 1.0, None, |_| far.clone());
        assert!(
            request
                .borrow()
                .as_ref()
                .unwrap()
                .try_result()
                .unwrap()
                .is_ok()
        );
        for time in [1.1, 1.2, 1.3] {
            smooth.update((100, 40), 1.0, time, 0.1, None, |_| far.clone());
        }
        assert_eq!(
            smooth.scrolls[&Id::str("measured-far-list")].offset.y,
            1620.0
        );
        assert!(!smooth.scrolls[&Id::str("measured-far-list")].is_animating());
        assert!(smooth.collection_alignments.is_empty());
        let owner =
            LayoutStore::find_by_id(&smooth.reconciler, Id::str("measured-far-list")).unwrap();
        smooth
            .apply_scroll_options(
                owner,
                ui_core::input::scroll::ScrollToOptions {
                    y: Some(0.0),
                    behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                    ..Default::default()
                },
                1.35,
            )
            .unwrap();
        smooth.update((100, 40), 1.0, 1.35, 0.05, None, |_| far.clone());
        for event in [
            ui_core::Event::PointerPressed {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
            ui_core::Event::PointerReleased {
                pos: Point::new(5.0, 5.0),
                button: ui_core::PointerButton::Primary,
            },
        ] {
            smooth.handle_at(&event, 1.4);
        }
        smooth.update((100, 40), 1.0, 1.5, 0.1, None, |_| far.clone());
        assert!(
            request
                .borrow()
                .as_ref()
                .unwrap()
                .try_result()
                .unwrap()
                .is_ok()
        );
        let owner =
            LayoutStore::find_by_id(&smooth.reconciler, Id::str("measured-far-list")).unwrap();
        assert!(
            !smooth.collection_alignments.is_empty(),
            "accepted smooth reveal retains its key until settled"
        );
        smooth.scroll_owned_delta(owner, Point::new(0.0, 40.0), false, false, 1.6);
        assert!(
            smooth.collection_alignments.is_empty(),
            "manual movement cancels retained key alignment"
        );
    }
    #[test]
    fn collection_key_requests_bind_source_generation_and_realize_distant_keys() {
        use ui_core::input::scroll::{ScrollAlignment, ScrollBehavior, ScrollError, ScrollOutcome};
        use ui_core::layout::engine::LayoutStore;
        use ui_core::{Rect, Size};
        struct Rows(Vec<Id>);
        impl ui_core::VirtualGeometry for Rows {
            fn extent(&self, size: Size) -> Result<Size, ui_core::ViewportBuildError> {
                Ok(Size::new(size.w, self.0.len() as f32 * 20.0))
            }
            fn window(
                &self,
                rectangle: Rect,
                _: f32,
            ) -> Result<Vec<Id>, ui_core::ViewportBuildError> {
                let axis = ui_core::layout::virtual_axis::FixedAxis::new(
                    self.0.len(),
                    20.0,
                    0.0,
                    0.0,
                    0.0,
                )
                .map_err(|_| ui_core::ViewportBuildError::InvalidExtent)?;
                Ok(axis
                    .window(rectangle.origin.y, rectangle.size.h, 0.0)
                    .map_err(|_| ui_core::ViewportBuildError::InvalidExtent)?
                    .realized
                    .filter_map(|index| self.0.get(index).copied())
                    .collect())
            }
            fn rectangle(&self, key: Id, size: Size) -> Option<Rect> {
                self.0
                    .iter()
                    .position(|candidate| *candidate == key)
                    .map(|index| Rect::new(0.0, index as f32 * 20.0, size.w, 20.0))
            }
        }
        let mut frame = lane("");
        let reference = ui_core::ElementRef::new();
        let generation = ui_core::CollectionGeneration::new();
        let pending = Rc::new(RefCell::new(None));
        let key = Rc::new(std::cell::Cell::new(Id::of(80usize)));
        let viewport = ui_core::VirtualViewport::new(
            Rc::new(Rows((0..100usize).map(Id::of).collect())),
            Rc::new(|key, _: ui_core::VirtualConstraints| ui_core::div().node_id(key).into()),
        )
        .generation(generation.clone())
        .bind(&reference)
        .node_id(Id::str("key-list"))
        .width(100.0)
        .height(40.0)
        .on(ui_core::EventKind::Click, {
            let pending = pending.clone();
            let key = key.clone();
            let reference = reference.clone();
            let generation = generation.clone();
            move |event| {
                *pending.borrow_mut() = Some(event.scroll_to_key(
                    &reference,
                    &generation,
                    key.get(),
                    ScrollAlignment::Start,
                    ScrollBehavior::Instant,
                ))
            }
        });
        let root = View::from(viewport.clone());
        frame.update((100, 40), 1.0, 0.0, 0.0, None, |_| root.clone());
        let submit = |frame: &mut TemplateFrame| {
            frame.handle_at(
                &ui_core::Event::PointerPressed {
                    pos: Point::new(5.0, 5.0),
                    button: ui_core::PointerButton::Primary,
                },
                0.5,
            );
            frame.handle_at(
                &ui_core::Event::PointerReleased {
                    pos: Point::new(5.0, 5.0),
                    button: ui_core::PointerButton::Primary,
                },
                0.5,
            );
            pending.borrow_mut().take().unwrap()
        };
        let first = LayoutStore::find_by_id(&frame.reconciler, Id::of(0usize)).unwrap();
        let request = submit(&mut frame);
        frame.update((100, 40), 1.0, 1.0, 1.0, None, |_| root.clone());
        assert_eq!(request.try_result(), Some(Ok(ScrollOutcome::Applied)));
        assert_eq!(frame.scrolls[&Id::str("key-list")].offset.y, 1600.0);
        assert!(LayoutStore::find_by_id(&frame.reconciler, Id::of(80usize)).is_some());
        let mut retired = Some(first);
        let mut held = false;
        while let Some(node) = retired.and_then(|id| frame.reconciler.node(id)) {
            held |= node.held;
            retired = node.parent;
        }
        assert!(
            frame.reconciler.node(first).is_none() || held,
            "the old row must leave live output, including during exit retention"
        );
        key.set(Id::of(10usize));
        let old_revision_request = submit(&mut frame);
        let revised_generation = generation.revised();
        let mut revised = viewport.clone().generation(revised_generation.clone());
        *revised.geometry_mut() = Rc::new(Rows((1..100usize).map(Id::of).collect()));
        let visible = LayoutStore::find_by_id(&frame.reconciler, Id::of(80usize)).unwrap();
        frame.invalidate_build();
        frame.update((100, 40), 1.0, 1.1, 0.1, None, |_| revised.clone().into());
        assert_eq!(
            old_revision_request.try_result(),
            Some(Err(ScrollError::CollectionChanged))
        );
        assert_eq!(frame.scrolls[&Id::str("key-list")].offset.y, 1580.0);
        assert_eq!(
            LayoutStore::find_by_id(&frame.reconciler, Id::of(80usize)),
            Some(visible)
        );
        assert_eq!(
            LayoutStore::geometry(&frame.reconciler, visible)
                .unwrap()
                .rect
                .origin
                .y,
            0.0
        );
        let mut deleted_anchor = revised.clone().generation(revised_generation.revised());
        *deleted_anchor.geometry_mut() = Rc::new(Rows(
            (1..100usize)
                .filter(|index| *index != 80)
                .map(Id::of)
                .collect(),
        ));
        frame.invalidate_build();
        frame.update((100, 40), 1.0, 1.2, 0.1, None, |_| {
            deleted_anchor.clone().into()
        });
        assert_eq!(frame.scrolls[&Id::str("key-list")].offset.y, 1560.0);
        let successor = LayoutStore::find_by_id(&frame.reconciler, Id::of(81usize)).unwrap();
        assert_eq!(
            LayoutStore::geometry(&frame.reconciler, successor)
                .unwrap()
                .rect
                .origin
                .y,
            20.0,
            "deleting the anchor preserves its surviving visible successor's position"
        );
        let stale = submit(&mut frame);
        let replacement = View::from(viewport.generation(ui_core::CollectionGeneration::new()));
        frame.invalidate_build();
        frame.update((100, 40), 1.0, 2.0, 1.0, None, |_| replacement.clone());
        assert_eq!(
            stale.try_result(),
            Some(Err(ScrollError::CollectionChanged))
        );
        assert_eq!(frame.scrolls[&Id::str("key-list")].offset.y, 1560.0);
        let removed = submit(&mut frame);
        frame.invalidate_build();
        frame.update((100, 40), 1.0, 3.0, 1.0, None, |_| ui_core::div().into());
        assert_eq!(
            removed.try_result(),
            Some(Err(ScrollError::Target(
                ui_core::tree::reference::TargetError::Removed
            )))
        );
    }

    #[test]
    fn suspended_lazy_scroll_waits_without_busy_frames_and_cannot_retarget_after_removal() {
        use ui_core::input::scroll::{ScrollBehavior, ScrollError, ScrollOutcome, ScrollToOptions};
        use ui_core::{Cx, Size};
        let mut frame = lane("");
        let target = ui_core::ElementRef::new();
        let request = Rc::new(RefCell::new(None::<ui_core::input::scroll::ScrollRequest>));
        let height = std::cell::Cell::new(0.0);
        let present = std::cell::Cell::new(true);
        let build = |_: &mut Cx<'_>| {
            let target = target.clone();
            let request = Rc::clone(&request);
            let mut root =
                ui_core::div()
                    .width(100.0)
                    .height(100.0)
                    .on(ui_core::EventKind::Click, {
                        let target = target.clone();
                        move |event| {
                            *request.borrow_mut() = Some(event.scroll_to(
                                &target,
                                ScrollToOptions {
                                    y: Some(400.0),
                                    behavior: ScrollBehavior::Instant,
                                    ..Default::default()
                                },
                            ))
                        }
                    });
            if present.get() {
                root = root.child(
                    ui_core::LazyViewport::new(
                        (),
                        |_: &(), snapshot: &ui_core::ViewportSnapshot| {
                            Ok(ui_core::ViewportContent {
                                extent: Size::new(snapshot.size.w, 2000.0),
                                slots: Vec::new(),
                            })
                        },
                    )
                    .bind(&target)
                    .node_id(Id::str("waiting-lazy"))
                    .width(100.0)
                    .height(height.get()),
                );
            }
            View::from(root)
        };
        frame.update((100, 100), 1.0, 0.0, 0.0, None, build);
        let click = |frame: &mut TemplateFrame| {
            for event in [
                ui_core::Event::PointerPressed {
                    pos: Point::new(5.0, 5.0),
                    button: ui_core::PointerButton::Primary,
                },
                ui_core::Event::PointerReleased {
                    pos: Point::new(5.0, 5.0),
                    button: ui_core::PointerButton::Primary,
                },
            ] {
                frame.handle_at(&event, 1.0);
            }
        };
        click(&mut frame);
        frame.update((100, 100), 1.0, 1.0, 1.0, None, build);
        assert_eq!(
            request.borrow().as_ref().unwrap().try_result(),
            None,
            "a suspended viewport has no valid range for acceptance"
        );
        assert!(
            !frame.has_pending_update(),
            "waiting for geometry must not spin frames"
        );
        height.set(40.0);
        frame.invalidate_build();
        frame.update((100, 100), 1.0, 2.0, 1.0, None, build);
        assert_eq!(
            request.borrow().as_ref().unwrap().try_result(),
            Some(Ok(ScrollOutcome::Applied))
        );
        assert_eq!(frame.scrolls[&Id::str("waiting-lazy")].offset.y, 400.0);
        height.set(0.0);
        frame.invalidate_build();
        frame.update((100, 100), 1.0, 3.0, 1.0, None, build);
        click(&mut frame);
        frame.update((100, 100), 1.0, 4.0, 1.0, None, build);
        assert_eq!(request.borrow().as_ref().unwrap().try_result(), None);
        present.set(false);
        frame.invalidate_build();
        frame.update((100, 100), 1.0, 5.0, 1.0, None, build);
        assert_eq!(
            request.borrow().as_ref().unwrap().try_result(),
            Some(Err(ScrollError::Target(
                ui_core::tree::reference::TargetError::Removed
            )))
        );
    }

    #[test]
    fn a_focused_editor_keeps_editing_keys_before_window_commands() {
        use ui_core::input::edit::{EditorCommand, EditorKeymap, TextEditor};
        use ui_core::{Event, Key, KeyChord, Modifiers, ShortcutId};
        let mut frame = lane("");
        let model = ui_core::Signal::new(frame.signals(), Id::str("editing"), || {
            TextEditor::new("alpha beta")
        });
        let commands = Rc::new(RefCell::new(Vec::new()));
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let keymap = RefCell::new(EditorKeymap::default());
        let read_only = std::cell::Cell::new(false);
        let build = |cx: &mut ui_core::Cx<'_>| {
            cx.request_focus(Id::str("field"));
            let commands = Rc::clone(&commands);
            let mut root = View::column().fill();
            for key in [
                Key::Char('a'),
                Key::Char('c'),
                Key::Char('x'),
                Key::Char('z'),
                Key::Char('l'),
            ] {
                root = root.window_shortcut(KeyChord::new(key, control), ShortcutId("window"));
            }
            root.window_shortcut(
                KeyChord::new(Key::Left, Modifiers::NONE),
                ShortcutId("window"),
            )
            .shortcut(
                KeyChord::new(Key::Home, Modifiers::NONE),
                ShortcutId("ancestor"),
            )
            .on(ui_core::EventKind::Shortcut, {
                let commands = Rc::clone(&commands);
                move |event| commands.borrow_mut().push(event.shortcut.unwrap())
            })
            .child(
                View::text_input()
                    .node_id(Id::str("field"))
                    .editor(model.clone())
                    .editor_keymap(keymap.borrow().clone())
                    .read_only(read_only.get())
                    .width(200.0)
                    .height(40.0)
                    .shortcut(
                        KeyChord::new(Key::Enter, Modifiers::NONE),
                        ShortcutId("field"),
                    )
                    .shortcut(
                        KeyChord::new(Key::Right, Modifiers::NONE),
                        ShortcutId("disabled-navigation"),
                    )
                    .shortcut(
                        KeyChord::new(Key::Escape, Modifiers::NONE),
                        ShortcutId("field"),
                    )
                    .on(ui_core::EventKind::Shortcut, {
                        let commands = Rc::clone(&commands);
                        move |event| {
                            if event.shortcut == Some(ShortcutId("disabled-navigation")) {
                                event.set_command_result(ui_core::CommandResult::Disabled);
                                return;
                            }
                            commands.borrow_mut().push(event.shortcut.unwrap());
                        }
                    }),
            )
            .child(
                View::column()
                    .width(20.0)
                    .height(20.0)
                    .sense(ui_core::Sense::FOCUSABLE),
            )
            .into()
        };
        frame.build((240, 80), 1.0, 0.0, 0.0, None, build);
        frame.handle_at(&Event::Modifiers(control), 0.1);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('a'),
            },
            0.2,
        );
        assert_eq!(model.peek().value().selection.range(), 0..10);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('c'),
            },
            0.3,
        );
        assert!(
            matches!(frame.take_copies().as_slice(), [crate::clipboard::ClipboardCommand::Copy { content: ui_core::input::clipboard::ClipboardContent::Text(text), .. }] if text == "alpha beta")
        );
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('x'),
            },
            0.4,
        );
        assert_eq!(model.peek().value().text, "");
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('z'),
            },
            0.5,
        );
        assert_eq!(model.peek().value().text, "alpha beta");
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('l'),
            },
            0.6,
        );
        assert_eq!(*commands.borrow(), [ShortcutId("window")]);
        frame.build((240, 80), 1.0, 0.7, 0.0, None, build);
        frame.handle_at(&Event::Modifiers(Modifiers::NONE), 0.8);
        frame.handle_at(&Event::KeyPressed { key: Key::Left }, 0.9);
        assert!(model.peek().value().selection.is_collapsed());
        frame.handle_at(&Event::KeyPressed { key: Key::Enter }, 1.0);
        assert_eq!(
            *commands.borrow(),
            [ShortcutId("window"), ShortcutId("field")]
        );
        frame.build((240, 80), 1.0, 1.05, 0.0, None, build);
        assert_eq!(frame.router.pending_shortcut(), None);
        let selection = model.peek().value().selection;
        frame.handle_at(&Event::KeyPressed { key: Key::Right }, 1.1);
        assert_eq!(model.peek().value().selection, selection);
        assert_eq!(
            frame.router.command_result(),
            ui_core::CommandResult::Disabled
        );
        frame.handle_at(&Event::KeyPressed { key: Key::End }, 1.2);
        frame.handle_at(&Event::KeyPressed { key: Key::Home }, 1.3);
        assert_eq!(model.peek().value().selection.caret.offset, 0);
        assert_eq!(
            *commands.borrow(),
            [ShortcutId("window"), ShortcutId("field")]
        );
        assert_eq!(
            frame.take_copies().len(),
            1,
            "drain the earlier cut publication"
        );
        frame.handle_at(&Event::KeyPressed { key: Key::Left }, 1.31);
        frame.handle_at(&Event::Modifiers(control), 1.32);
        for key in [
            Key::Char('c'),
            Key::Char('x'),
            Key::Char('z'),
            Key::Char('z'),
        ] {
            frame.handle_at(&Event::KeyPressed { key }, 1.33);
            assert_eq!(
                frame.router.command_result(),
                ui_core::CommandResult::Handled
            );
            assert_eq!(
                *commands.borrow(),
                [ShortcutId("window"), ShortcutId("field")]
            );
        }
        assert!(frame.take_copies().is_empty());
        frame.handle_at(&Event::Modifiers(Modifiers::NONE), 1.34);
        frame.handle_at(&Event::Text("A".into()), 1.35);
        assert_eq!(model.peek().value().text, "Aalpha beta");
        frame.handle_at(
            &Event::Preedit(Some(ui_core::input::ime::Preedit::new("ni", 2))),
            1.4,
        );
        for key in [Key::Enter, Key::Escape, Key::Tab] {
            frame.handle_at(&Event::KeyPressed { key }, 1.5);
            assert!(model.peek().preedit().is_some());
            assert_eq!(
                *commands.borrow(),
                [ShortcutId("window"), ShortcutId("field")]
            );
        }
        frame.handle_at(&Event::Modifiers(control), 1.6);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('l'),
            },
            1.61,
        );
        assert!(model.peek().preedit().is_some());
        assert_eq!(
            *commands.borrow(),
            [
                ShortcutId("window"),
                ShortcutId("field"),
                ShortcutId("window")
            ]
        );
        frame.handle_at(
            &Event::Ime(ui_core::input::ime::ImeUpdate {
                commit: Some("你".into()),
                ..Default::default()
            }),
            1.7,
        );
        assert_eq!(model.peek().value().text, "A你alpha beta");
        assert!(model.peek().preedit().is_none());
        keymap
            .borrow_mut()
            .rebind(EditorCommand::Copy, KeyChord::new(Key::Char('j'), control));
        frame.invalidate_build();
        frame.build((240, 80), 1.0, 1.8, 0.0, None, build);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('a'),
            },
            1.81,
        );
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('c'),
            },
            1.82,
        );
        assert_eq!(
            commands.borrow().len(),
            4,
            "the old copy chord reaches the window"
        );
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('j'),
            },
            1.83,
        );
        assert!(
            matches!(frame.take_copies().as_slice(), [crate::clipboard::ClipboardCommand::Copy {
            content: ui_core::input::clipboard::ClipboardContent::Text(text), ..
        }] if text == "A你alpha beta")
        );
        assert_eq!(commands.borrow().len(), 4);
        read_only.set(true);
        frame.invalidate_build();
        frame.build((240, 80), 1.0, 1.9, 0.0, None, build);
        let held = model.peek().value().clone();
        for key in [Key::Char('x'), Key::Char('z')] {
            frame.handle_at(&Event::KeyPressed { key }, 1.91);
            assert_eq!(
                frame.router.command_result(),
                ui_core::CommandResult::Disabled
            );
        }
        frame.handle_at(&Event::Text("blocked".into()), 1.92);
        frame.handle_at(
            &Event::Ime(ui_core::input::ime::ImeUpdate {
                commit: Some("blocked".into()),
                ..Default::default()
            }),
            1.93,
        );
        assert_eq!(model.peek().value(), &held);
        assert_eq!(commands.borrow().len(), 4);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('j'),
            },
            1.94,
        );
        assert_eq!(
            frame.take_copies().len(),
            1,
            "read-only still permits copying"
        );
        read_only.set(false);
        let logo = Modifiers {
            logo: true,
            ..Modifiers::NONE
        };
        *keymap.borrow_mut() = EditorKeymap::with_primary(logo);
        frame.invalidate_build();
        frame.build((240, 80), 1.0, 2.0, 0.0, None, build);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('c'),
            },
            2.01,
        );
        assert_eq!(
            commands.borrow().len(),
            5,
            "Control is no longer the primary modifier"
        );
        frame.handle_at(&Event::Modifiers(logo), 2.02);
        frame.handle_at(
            &Event::KeyPressed {
                key: Key::Char('c'),
            },
            2.03,
        );
        assert_eq!(frame.take_copies().len(), 1);
        assert_eq!(commands.borrow().len(), 5);
    }

    #[test]
    fn editor_tab_insertion_keeps_a_focus_exit_and_read_only_ownership() {
        use ui_core::input::edit::{EditorKeymap, TextEditor};
        use ui_core::{Event, Key, Modifiers};
        let mut frame = lane("");
        let model = ui_core::Signal::new(frame.signals(), Id::str("tab-editor"), || {
            TextEditor::new("ab")
        });
        let read_only = std::cell::Cell::new(false);
        let before = ui_core::ElementRef::new();
        let after = ui_core::ElementRef::new();
        let build = |_cx: &mut ui_core::Cx<'_>| {
            View::column()
                .fill()
                .child(
                    View::column()
                        .bind(&before)
                        .sense(ui_core::Sense::FOCUSABLE)
                        .width(20.0)
                        .height(20.0),
                )
                .child(
                    View::text_input()
                        .node_id(Id::str("field"))
                        .editor(model.clone())
                        .multiline(true)
                        .editor_keymap(EditorKeymap::default().with_tab_insertion())
                        .read_only(read_only.get())
                        .width(180.0)
                        .height(40.0),
                )
                .child(
                    View::column()
                        .bind(&after)
                        .sense(ui_core::Sense::FOCUSABLE)
                        .width(20.0)
                        .height(20.0),
                )
                .into()
        };
        frame.build((240, 80), 1.0, 0.0, 0.0, None, build);
        frame.handle_at(
            &Event::PointerPressed {
                pos: Point::new(10.0, 30.0),
                button: ui_core::PointerButton::Primary,
            },
            0.1,
        );
        frame.handle_at(
            &Event::PointerReleased {
                pos: Point::new(10.0, 30.0),
                button: ui_core::PointerButton::Primary,
            },
            0.2,
        );
        let owner = frame.router.focused().unwrap();
        model.update(|editor| {
            editor.set_selection(ui_core::TextSelection::new(0, 2));
        });
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 0.3);
        assert_eq!(model.get().value().text, "\t");
        assert_eq!(frame.router.focused(), Some(owner));
        frame.handle_at(
            &Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }),
            0.4,
        );
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 0.5);
        assert_eq!(
            frame.router.focused(),
            Some(frame.reconciler.resolve(&after).unwrap())
        );
        frame.handle_at(
            &Event::Modifiers(Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::NONE
            }),
            0.6,
        );
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 0.7);
        assert_ne!(
            frame.router.focused(),
            Some(owner),
            "an unrelated control does not inherit editor exit bindings"
        );
        frame.router.focus(&frame.reconciler, owner);
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 0.8);
        assert_eq!(
            frame.router.focused(),
            Some(frame.reconciler.resolve(&before).unwrap())
        );
        frame.router.focus(&frame.reconciler, owner);
        read_only.set(true);
        frame.invalidate_build();
        frame.build((240, 80), 1.0, 0.9, 0.1, None, build);
        frame.handle_at(&Event::Modifiers(Modifiers::NONE), 1.0);
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 1.1);
        assert_eq!(
            frame.router.command_result(),
            ui_core::CommandResult::Disabled
        );
        assert_eq!(model.get().value().text, "\t");
        assert_eq!(frame.router.focused(), Some(owner));
        frame.handle_at(
            &Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }),
            1.2,
        );
        frame.handle_at(&Event::KeyPressed { key: Key::Tab }, 1.3);
        assert_eq!(
            frame.router.focused(),
            Some(frame.reconciler.resolve(&after).unwrap())
        );
    }

    #[test]
    fn escape_cancels_one_selection_session_before_the_popup() {
        use ui_core::view::Callback;
        use ui_core::{Event, Key, PointerButton, Popup, PopupDismissReason};
        let mut frame = lane("");
        let dismissed = Rc::new(std::cell::Cell::new(0));
        let build = |_cx: &mut ui_core::Cx<'_>| {
            let dismissed = Rc::clone(&dismissed);
            Popup::new(Point::ZERO)
                .width(220.0)
                .height(60.0)
                .on_dismiss(Callback::new(move |reason| {
                    assert_eq!(reason, PopupDismissReason::Escape);
                    dismissed.set(dismissed.get() + 1);
                }))
                .child(
                    View::text_input()
                        .text_value("abcdef")
                        .width(180.0)
                        .height(40.0),
                )
                .into()
        };
        frame.build((240, 80), 1.0, 0.0, 0.0, None, build);
        let start = Point::new(15.0, 15.0);
        frame.handle_at(
            &Event::PointerPressed {
                pos: start,
                button: PointerButton::Primary,
            },
            0.1,
        );
        frame.handle_at(
            &Event::PointerMoved {
                pos: Point::new(70.0, 15.0),
            },
            0.2,
        );
        let owner = frame.router.focused().unwrap();
        let editor = frame.reconciler.editor(owner).unwrap();
        assert_eq!(frame.router.selecting(), Some(owner));
        let selection = editor.with(|model| model.value().selection);
        assert!(frame.handle_at(&Event::KeyPressed { key: Key::Escape }, 0.3));
        assert_eq!(dismissed.get(), 0);
        assert_eq!(frame.router.captured(), None);
        assert_eq!(frame.router.focused(), Some(owner));
        frame.handle_at(
            &Event::PointerReleased {
                pos: Point::new(160.0, 15.0),
                button: PointerButton::Primary,
            },
            0.4,
        );
        assert_eq!(editor.with(|model| model.value().selection), selection);
        frame.handle_at(&Event::KeyPressed { key: Key::Escape }, 0.5);
        assert_eq!(dismissed.get(), 1);

        frame.handle_at(
            &Event::Preedit(Some(ui_core::input::ime::Preedit::new("ni", 2))),
            0.6,
        );
        frame.handle_at(&Event::KeyPressed { key: Key::Escape }, 0.8);
        assert_eq!(dismissed.get(), 1);
        assert!(editor.with(|model| model.preedit().is_some()));
        assert_eq!(frame.router.focused(), Some(owner));
    }

    #[test]
    fn a_retained_native_drag_exports_only_the_source_pixels_at_surface_scale() {
        use ui_core::{Color, Event, PointerButton};
        let mut frame = lane("");
        let build = |_: &mut ui_core::Cx<'_>| {
            View::column()
                .fill()
                .background(Color::BLACK)
                .child(
                    View::column()
                        .width(40.0)
                        .height(20.0)
                        .background(Color::rgb(1.0, 0.0, 0.0))
                        .drag_data(Rc::new(ui_core::DragData::bytes(
                            "text/plain",
                            b"file".to_vec(),
                        )))
                        .drag_out(),
                )
                .into()
        };
        for scale in [1.0_f32, 1.5, 2.0] {
            frame.build((80, 60), scale, 0.0, 0.0, None, build);
            frame.handle_at(
                &Event::PointerPressed {
                    pos: Point::new(5.0, 6.0),
                    button: PointerButton::Primary,
                },
                0.1,
            );
            frame.handle_at(
                &Event::PointerMoved {
                    pos: Point::new(25.0, 30.0),
                },
                0.2,
            );
            frame.build((80, 60), scale, 0.3, 0.0, None, build);
            let drag = frame.take_native_drag().unwrap();
            let image = drag
                .image
                .expect("a retained source must provide a drag image");
            assert_eq!(image.size, ((40.0 * scale) as u32, (20.0 * scale) as u32));
            assert_eq!(
                image.hotspot,
                ((5.0 * scale).round() as i32, (6.0 * scale).round() as i32)
            );
            assert_eq!(image.logical_size, (40, 20));
            assert_eq!(image.logical_hotspot, (5, 6));
            assert!(
                image
                    .bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| *pixel == [0, 0, 255, 255]),
                "the parent background must never enter the image"
            );
            assert!(frame.take_native_drag().is_none());
            frame.handle_at(
                &Event::Dnd(ui_core::DndEvent::Finished { outcome: None }),
                0.4,
            );
        }
    }

    #[test]
    fn paint_updates_skip_measurement_while_metric_updates_refresh_geometry() {
        use std::cell::Cell;
        use ui_core::{Content, ContentChanges, MeasureCtx, Measured, PaintCtx, Size};
        struct Payload {
            measures: Rc<Cell<usize>>,
            width: f32,
            ink: ui_core::Color,
        }
        impl Content for Payload {
            type State = ();
            fn create_state(&self) {}
            fn update_state(&self, previous: &Self, _: &mut ()) -> ContentChanges {
                let mut changes = ContentChanges::empty();
                if self.width != previous.width {
                    changes |= ContentChanges::LAYOUT | ContentChanges::PAINT;
                }
                if self.ink != previous.ink {
                    changes |= ContentChanges::PAINT;
                }
                changes
            }
            fn measure(&self, _: &mut (), _: &mut MeasureCtx<'_>) -> Measured {
                self.measures.set(self.measures.get() + 1);
                Measured {
                    content: Size::new(self.width, self.width),
                    ..Measured::default()
                }
            }
            fn paint(&self, _: &(), _: &mut PaintCtx<'_>) {}
        }
        for boundary in ["normal", "lazy", "popup", "lazy-popup"] {
            let mut frame = lane("");
            let measures = Rc::new(Cell::new(0));
            let content = ui_core::ElementRef::new();
            let width = ui_core::Signal::new(frame.signals(), Id::str("phase/width"), || 10.0);
            let ink = ui_core::Signal::new(frame.signals(), Id::str("phase/ink"), || {
                ui_core::Color::BLACK
            });
            let view = |_: &mut ui_core::Cx<'_>| {
                let width = width.clone();
                let ink = ink.clone();
                let measures = measures.clone();
                let content = content.clone();
                View::reactive(move |_| -> View {
                    let payload = ui_core::div().bind(&content).child(View::content(Payload {
                        measures: measures.clone(),
                        width: width.get(),
                        ink: ink.get(),
                    }));
                    match boundary {
                        "lazy" | "lazy-popup" => {
                            let surface = ui_core::LazyViewport::new(
                                (width.get(), ink.get()),
                                move |_: &(f32, ui_core::Color),
                                      snapshot: &ui_core::ViewportSnapshot| {
                                    Ok(ui_core::ViewportContent {
                                        extent: snapshot.size,
                                        slots: vec![ui_core::ViewportSlot {
                                            identity: Id::str("payload"),
                                            rectangle: ui_core::Rect::from_origin_size(
                                                Point::ZERO,
                                                snapshot.size,
                                            ),
                                            content: payload.clone().into(),
                                        }],
                                    })
                                },
                            )
                            .width(100.0)
                            .height(50.0);
                            if boundary == "lazy-popup" {
                                ui_core::Popup::new(Point::ZERO).child(surface).into()
                            } else {
                                surface.into()
                            }
                        }
                        "popup" => ui_core::Popup::new(Point::ZERO).child(payload).into(),
                        _ => payload.into(),
                    }
                })
                .into()
            };
            frame.build((100, 60), 1.0, 0.0, 0.0, None, view);
            let initial = measures.get();
            assert!(initial > 0);
            ink.set(ui_core::Color::WHITE);
            frame.build((100, 60), 1.0, 0.0, 0.0, None, view);
            assert_eq!(
                measures.get(),
                initial,
                "{boundary}: paint must not enter content measurement"
            );
            width.set(30.0);
            frame.build((100, 60), 1.0, 0.0, 0.0, None, view);
            assert!(
                measures.get() > initial,
                "{boundary}: metrics must invalidate layout"
            );
            let node = frame.reconciler.resolve(&content).unwrap();
            let child = frame.reconciler.node(node).unwrap().children[0];
            assert_eq!(
                ui_core::layout::engine::LayoutStore::view(&frame.reconciler, child)
                    .unwrap()
                    .rect
                    .size
                    .h,
                30.0,
                "{boundary}: changed metrics must reach geometry"
            );
        }
    }

    #[test]
    fn indication_frames_repaint_without_rebuilding_or_measuring_and_stop_when_done() {
        use std::cell::Cell;
        use ui_core::render::draw::RectPrim;
        use ui_core::{
            Color, Content, Indication, IndicationFrame, IndicationPaintCtx, InteractionEvent,
        };
        use ui_core::{MeasureCtx, Measured, PaintCtx, PointerButton, Size};

        #[derive(PartialEq)]
        struct Feedback;
        impl Indication for Feedback {
            type State = (Option<f64>, f32);

            fn create_state(&self) -> Self::State {
                (None, 0.0)
            }

            fn interact(&self, state: &mut Self::State, interaction: InteractionEvent, now: f64) {
                if matches!(interaction, InteractionEvent::PressStarted { .. }) {
                    state.0 = Some(now);
                }
                if matches!(interaction, InteractionEvent::PressCancelled { .. }) {
                    state.0 = None;
                }
            }

            fn advance(&self, state: &mut Self::State, frame: IndicationFrame) -> bool {
                state.1 = state.0.map_or(0.0, |start| {
                    (1.0 - ((frame.now - start) / 0.3) as f32).clamp(0.0, 1.0)
                });
                state.1 > 0.0
            }

            fn paint(&self, state: &Self::State, cx: &mut IndicationPaintCtx<'_>) {
                if state.1 > 0.0 {
                    cx.list.push_rect(
                        cx.owner,
                        RectPrim {
                            rect: cx.rect,
                            radius: cx.corners,
                            fill: Color::rgba(1.0, 0.0, 0.0, state.1),
                            gradient: None,
                            border: None,
                            border_gradient: None,
                            notch: None,
                        },
                    );
                }
            }
        }
        struct MeasureCounter(Rc<Cell<usize>>);
        impl Content for MeasureCounter {
            type State = ();
            fn create_state(&self) {}
            fn update_state(&self, _: &Self, _: &mut ()) -> ui_core::ContentChanges {
                ui_core::ContentChanges::empty()
            }
            fn measure(&self, _: &mut (), _: &mut MeasureCtx<'_>) -> Measured {
                self.0.set(self.0.get() + 1);
                Measured {
                    content: Size::new(10.0, 10.0),
                    ..Measured::default()
                }
            }
            fn paint(&self, _: &(), _: &mut PaintCtx<'_>) {}
        }
        let mut frame = lane("");
        let builds = Cell::new(0);
        let measures = Rc::new(Cell::new(0));
        let mounted = ui_core::Signal::new(frame.signals(), Id::str("feedback/mounted"), || true);
        let view = |cx: &mut ui_core::Cx<'_>| {
            builds.set(builds.get() + 1);
            cx.canvas(ui_core::render::draw::Canvas {
                id: ui_core::render::draw::CanvasId(80),
                size: (1, 1),
                version: 7,
                list: ui_core::render::draw::DrawList::default(),
            });
            if mounted.get() {
                ui_core::div()
                    .width(80.0)
                    .height(40.0)
                    .background(Color::WHITE)
                    .indication(Feedback)
                    .child(View::content(MeasureCounter(measures.clone())))
                    .into()
            } else {
                ui_core::div()
                    .width(80.0)
                    .height(40.0)
                    .background(Color::WHITE)
                    .into()
            }
        };
        frame.build((100, 60), 1.0, 0.0, 0.0, None, view);
        frame.skip();
        let point = Point::new(20.0, 20.0);
        frame.handle_at(
            &ui_core::Event::PointerPressed {
                pos: point,
                button: PointerButton::Primary,
            },
            1.0,
        );
        frame.handle_at(
            &ui_core::Event::PointerReleased {
                pos: point,
                button: PointerButton::Primary,
            },
            1.01,
        );
        frame.build((100, 60), 1.0, 1.01, 0.01, Some(point), view);
        frame.skip();
        assert!(
            frame.is_animating(),
            "accepted feedback must keep frames due"
        );
        assert_eq!(frame.next_wake(), Some(std::time::Duration::ZERO));
        let before = (builds.get(), measures.get());
        let damage = frame.build((100, 60), 1.0, 1.15, 0.05, Some(point), view);
        assert!(
            !damage.is_none(),
            "a changed feedback primitive must damage the surface"
        );
        assert_eq!(
            (builds.get(), measures.get()),
            before,
            "paint-only frames must not rebuild or solve layout"
        );
        assert_eq!(
            frame.canvases.len(),
            1,
            "repaint must republish retained canvas declarations"
        );
        assert_eq!(frame.canvases[0].version, 7);
        let sample = frame
            .surface
            .resolved()
            .prims
            .rects
            .iter()
            .find(|rect| rect.fill.r == 1.0 && rect.fill.g == 0.0)
            .unwrap();
        assert!((sample.fill.a - 0.5).abs() < 0.001);
        frame.skip();
        let damage = frame.build((100, 60), 1.0, 1.4, 0.05, Some(point), view);
        assert!(!damage.is_none(), "the final frame must erase the feedback");
        assert!(!frame.is_animating());
        assert_eq!(frame.next_wake(), None);
        assert_eq!((builds.get(), measures.get()), before);
        frame.skip();

        frame.handle_at(
            &ui_core::Event::PointerPressed {
                pos: point,
                button: PointerButton::Primary,
            },
            2.0,
        );
        frame.build((100, 60), 1.0, 2.0, 0.0, Some(point), view);
        assert!(frame.is_animating());
        let before_resize = (builds.get(), measures.get());
        frame.build((120, 60), 1.0, 2.01, 0.01, Some(point), view);
        assert!(
            builds.get() > before_resize.0 && measures.get() > before_resize.1,
            "viewport changes must still rebuild and solve layout"
        );
        mounted.set(false);
        frame.build((120, 60), 1.0, 2.05, 0.05, Some(point), view);
        assert!(!frame.is_animating(), "removal must stop feedback demand");
        assert!(
            builds.get() > before.0,
            "signal updates must leave the paint-only lane"
        );
    }

    #[test]
    fn component_motion_keeps_frames_due_until_it_settles_or_unmounts() {
        use ui_core::{AnimSpec, Color, Component, ComponentDefinition, Cx, Easing, Styled};

        #[derive(Clone, PartialEq)]
        struct Motion {
            target: f32,
            clock: bool,
        }
        impl ComponentDefinition for Motion {}
        impl Component for Motion {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let spec = AnimSpec::new(0.3, Easing::Linear);
                let width = cx.animate(Id::str("motion/width"), self.target, spec);
                let color = cx.animate_colour(
                    Id::str("motion/color"),
                    Color::rgba(self.target / 100.0, 0.0, 0.0, 1.0),
                    spec,
                );
                let spring = cx.spring(Id::str("motion/spring"), self.target, 200.0, 25.0);
                let age = if self.clock {
                    cx.age(Id::str("motion/age"))
                } else {
                    0.0
                };
                ui_core::div()
                    .width(width)
                    .height(spring.x + age)
                    .background(color)
            }
        }
        let mut frame = lane("");
        let mounted = ui_core::Signal::new(frame.signals(), Id::str("motion/mounted"), || true);
        let build = |frame: &mut TemplateFrame, time, target, clock| {
            frame.build((200, 200), 1.0, time, 1.0 / 60.0, None, |_| {
                if mounted.get() {
                    Motion { target, clock }.into()
                } else {
                    View::empty()
                }
            });
            frame.skip();
        };
        build(&mut frame, 0.0, 20.0, false);
        assert!(!frame.is_animating());
        build(&mut frame, 0.1, 100.0, false);
        assert!(
            frame.is_animating(),
            "component motion must request another frame"
        );
        assert_eq!(frame.next_wake(), Some(std::time::Duration::ZERO));
        build(&mut frame, 0.2, 100.0, false);
        assert!(
            (frame.anim.value(Id::str("motion/width"), 0.2).unwrap() - 46.666668).abs() < 0.001
        );
        for index in 13..=180 {
            build(&mut frame, index as f64 / 60.0, 100.0, false);
        }
        assert!(
            !frame.is_animating(),
            "settled motion must let the window sleep"
        );
        assert!(
            (frame.anim.spring_value(Id::str("motion/spring")).unwrap().x - 100.0).abs() < 0.01
        );
        build(&mut frame, 3.1, 100.0, true);
        assert!(frame.is_animating(), "a mounted age reader requires frames");
        mounted.set(false);
        build(&mut frame, 3.2, 100.0, true);
        assert!(
            !frame.is_animating(),
            "an unmounted clock must stop requesting frames"
        );
        assert_eq!(frame.next_wake(), None);
    }

    #[test]
    fn an_event_handler_can_scroll_an_engine_owned_scroller_by_id() {
        use ui_core::Event;
        use ui_core::input::handlers::EventKind;
        use ui_core::input::scroll::{ScrollBehavior, ScrollToOptions};
        use ui_core::layout::{Clip, Overflow};

        let mut frame = lane("");
        let fired = Rc::new(std::cell::Cell::new(0));
        let handler_fired = Rc::clone(&fired);
        let view = || {
            let fired = Rc::clone(&handler_fired);
            ui_core::div()
                .stack()
                .relative()
                .width(200.0)
                .height(100.0)
                .child(
                    ui_core::div()
                        .width(200.0)
                        .height(100.0)
                        .node_id(Id::str("page"))
                        .sense(ui_core::Sense::SCROLL_OWNED)
                        .clip(Clip {
                            x: Overflow::Hidden,
                            y: Overflow::Scroll,
                        })
                        .child(ui_core::div().width(200.0).height(400.0)),
                )
                .child(
                    // A stand-in for the bar's track: the same handler shape a
                    // scrollbar installs, keyed by the scroller's author id. It is a
                    // sibling overlay, so the scroller's offset never moves it.
                    ui_core::div()
                        .absolute()
                        .inset(ui_core::layout::LenInsets {
                            top: ui_core::layout::Len::Px(0.0),
                            right: ui_core::layout::Len::Px(0.0),
                            ..ui_core::layout::LenInsets::AUTO
                        })
                        .width(10.0)
                        .height(100.0)
                        .node_id(Id::str("bar"))
                        .on(
                            EventKind::DragStarted | EventKind::DragMoved,
                            move |event| {
                                fired.set(fired.get() + 1);
                                let Some(local) = event.local else {
                                    return;
                                };
                                event.scroll_to_id(
                                    Id::str("page"),
                                    ScrollToOptions {
                                        x: None,
                                        y: Some(local.y * 2.0),
                                        behavior: ScrollBehavior::Instant,
                                    },
                                );
                            },
                        ),
                )
                .into()
        };
        frame.build((200, 100), 1.0, 0.0, 0.0, None, |_| view());
        frame.handle_at(
            &Event::PointerPressed {
                pos: Point::new(195.0, 10.0),
                button: ui_core::PointerButton::Primary,
            },
            1.0,
        );
        frame.handle_at(
            &Event::PointerMoved {
                pos: Point::new(195.0, 50.0),
            },
            1.05,
        );
        assert_eq!(fired.get(), 1, "the drag handler ran");
        // A handler's scroll request is applied by the frame, after layout, so the
        // next build is where the offset becomes observable.
        frame.build(
            (200, 100),
            1.0,
            1.05,
            0.0,
            Some(Point::new(195.0, 50.0)),
            |_| view(),
        );
        assert_eq!(frame.scrolls[&Id::str("page")].offset.y, 100.0);
        frame.handle_at(
            &Event::PointerMoved {
                pos: Point::new(195.0, 60.0),
            },
            1.1,
        );
        frame.build(
            (200, 100),
            1.0,
            1.1,
            0.0,
            Some(Point::new(195.0, 60.0)),
            |_| view(),
        );
        assert_eq!(frame.scrolls[&Id::str("page")].offset.y, 120.0);
        frame.handle_at(
            &Event::PointerReleased {
                pos: Point::new(195.0, 60.0),
                button: ui_core::PointerButton::Primary,
            },
            1.15,
        );
    }

    #[test]
    fn retained_editors_keep_models_and_publish_only_committed_text_to_ime() {
        use ui_core::Event;
        use ui_core::input::edit::{EditDecision, TextEditor};
        use ui_core::input::ime::Preedit;
        use ui_core::reactive::signal::Signal;

        {
            let mut preview = lane(
                ".field { font-size: 16px; color: #000000; box-sizing: border-box; }\n\
                 .field:placeholder-shown { background-color: #ff0000; }\n\
                 .field::placeholder { font-size: 30px; color: #ff0000;\n\
                     width: 999px; padding: 99px; transform: translateX(99px); }\n\
                 .field:focus::placeholder { color: #0000ff; }\n\
                 .field::placeholder:focus { color: #00ff00; }",
            );
            let field = |_cx: &mut ui_core::Cx<'_>| {
                View::text_input()
                    .class("field")
                    .placeholder("Hint")
                    .width(120.0)
                    .height(50.0)
                    .padding(8.0)
                    .into()
            };
            preview.build((240, 80), 1.0, 0.0, 0.0, None, field);
            let owner = preview.reconciler.root().unwrap();
            let snapshot = |frame: &mut TemplateFrame| {
                let editor = frame.surface.text_primitive(owner).unwrap().clone();
                let mut hints = Vec::new();
                let mut fill = ui_core::Color::TRANSPARENT;
                frame.surface.paint(|list, _| {
                    fill = list
                        .owners
                        .rects
                        .iter()
                        .zip(&list.prims.rects)
                        .find(|(node, _)| **node == owner)
                        .map_or(ui_core::Color::TRANSPARENT, |(_, rect)| rect.fill);
                    hints.extend(
                        list.prims
                            .texts
                            .iter()
                            .filter(|text| text.block.runs.iter().any(|run| run.text == "Hint"))
                            .map(|text| {
                                (
                                    text.block.base_style.as_ref().unwrap().size,
                                    text.ink,
                                    text.origin == editor.origin,
                                )
                            }),
                    );
                });
                let view =
                    ui_core::layout::engine::LayoutStore::view(&frame.reconciler, owner).unwrap();
                (
                    hints,
                    editor.block.is_empty(),
                    editor.block.base_style.as_ref().unwrap().size,
                    view.rect.size.w,
                    view.used_inset.left,
                    fill,
                )
            };
            let mut trace = vec![snapshot(&mut preview)];
            preview.handle(&Event::KeyPressed {
                key: ui_core::Key::Tab,
            });
            preview.build((240, 80), 1.0, 0.1, 0.1, None, field);
            trace.push(snapshot(&mut preview));
            let editor = preview.reconciler.editor(owner).unwrap();
            editor.update(|editor| editor.set_preedit(Some(Preedit::new("preedit", 7))));
            preview.build((240, 80), 1.0, 0.2, 0.1, None, field);
            trace.push(snapshot(&mut preview));
            editor.update(|editor| editor.set_preedit(None));
            preview.build((240, 80), 1.0, 0.3, 0.1, None, field);
            trace.push(snapshot(&mut preview));
            let replacement = ui_css::StyleEnv::parse(
                ".field { font-size: 18px; color: #ff00ff; box-sizing: border-box; }\n\
                 .field:placeholder-shown { background-color: #ff0000; }\n\
                 .field::placeholder { font-size: 1.5em; }",
            )
            .unwrap();
            preview.set_style_pass(
                preview.style_resolver.clone(),
                Some(root_style_env(None, Some(&replacement))),
            );
            preview.build((240, 80), 1.0, 0.4, 0.1, None, field);
            trace.push(snapshot(&mut preview));
            assert_eq!(
                trace,
                vec![
                    (
                        vec![(30.0, ui_core::Color::rgb(1.0, 0.0, 0.0), true)],
                        true,
                        16.0,
                        120.0,
                        8.0,
                        ui_core::Color::rgb(1.0, 0.0, 0.0)
                    ),
                    (
                        vec![(30.0, ui_core::Color::rgb(0.0, 0.0, 1.0), true)],
                        true,
                        16.0,
                        120.0,
                        8.0,
                        ui_core::Color::rgb(1.0, 0.0, 0.0)
                    ),
                    (vec![], false, 16.0, 120.0, 8.0, ui_core::Color::TRANSPARENT),
                    (
                        vec![(30.0, ui_core::Color::rgb(0.0, 0.0, 1.0), true)],
                        true,
                        16.0,
                        120.0,
                        8.0,
                        ui_core::Color::rgb(1.0, 0.0, 0.0)
                    ),
                    (
                        vec![(27.0, ui_core::Color::rgb(1.0, 0.0, 1.0), true)],
                        true,
                        18.0,
                        120.0,
                        8.0,
                        ui_core::Color::rgb(1.0, 0.0, 0.0)
                    ),
                ],
                "hint styling, origin focus and editing geometry stay independent through composition"
            );
        }

        {
            let mut popup_frame = lane("");
            let anchor = ui_core::ElementRef::new();
            let field = ui_core::ElementRef::new();
            let notifications = Rc::new(std::cell::Cell::new(0));
            let build = |frame: &mut TemplateFrame, now, anchor_key| {
                frame.invalidate_layout();
                frame.routing_changed = false;
                frame.build((240, 120), 1.0, now, 0.1, None, |cx| {
                    cx.request_focus(Id::str("popup-editor"));
                    ui_core::div()
                        .child(
                            ui_core::div()
                                .key(anchor_key)
                                .bind(&anchor)
                                .width(40.0)
                                .height(20.0),
                        )
                        .child(
                            ui_core::Popup::new(&anchor)
                                .key("popup")
                                .on_dismiss(ui_core::view::Callback::new({
                                    let notifications = notifications.clone();
                                    move |_| notifications.set(notifications.get() + 1)
                                }))
                                .child(
                                    ui_core::TextInput::new()
                                        .bind(&field)
                                        .node_id(Id::str("popup-editor"))
                                        .width(120.0)
                                        .height(30.0),
                                ),
                        )
                        .into()
                });
            };
            build(&mut popup_frame, 0.0, "original");
            let editor_id = popup_frame.reconciler.resolve(&field).unwrap();
            let editor = popup_frame.reconciler.editor(editor_id).unwrap();
            assert_eq!(popup_frame.router.focused(), Some(editor_id));
            editor.update(|model| model.set_preedit(Some(Preedit::new("pending", 7))));
            build(&mut popup_frame, 0.1, "replacement");
            assert_ne!(popup_frame.router.focused(), Some(editor_id));
            assert!(popup_frame.reconciler.editor(editor_id).is_none());
            assert!(editor.with(|model| model.preedit().is_none()));
            assert!(popup_frame.ime_state().surrounding.is_none());
            assert_eq!(notifications.get(), 1);
            build(&mut popup_frame, 0.2, "replacement");
            assert_eq!(notifications.get(), 1);
        }

        {
            let mut scoped = lane("");
            let base = ui_core::ElementRef::new();
            let entry = ui_core::ElementRef::new();
            let build = |scoped: &mut TemplateFrame, now, open, explicit, remove_base| {
                scoped.invalidate_layout();
                scoped.routing_changed = false;
                scoped.build((240, 120), 1.0, now, 0.1, None, |cx| {
                    if explicit {
                        cx.request_focus(Id::str("base-editor"));
                        cx.request_focus(Id::str("missing-editor"));
                    }
                    ui_core::div()
                        .child_if(!remove_base, || {
                            ui_core::TextInput::new()
                                .key("base")
                                .node_id(Id::str("base-editor"))
                                .bind(&base)
                                .text_value("committed")
                                .width(180.0)
                                .height(40.0)
                        })
                        .child_if(open, || {
                            ui_core::FocusScope::new()
                                .key("editor-scope")
                                .initial_focus(&entry)
                                .restore_focus(ui_core::RestoreFocus::Previous)
                                .child(
                                    ui_core::TextInput::new()
                                        .bind(&entry)
                                        .width(180.0)
                                        .height(40.0),
                                )
                        })
                        .into()
                });
            };
            scoped.native_focused = true;
            build(&mut scoped, 0.0, false, true, false);
            let original = scoped.reconciler.resolve(&base).unwrap();
            let editor = scoped.reconciler.editor(original).unwrap();
            editor.update(|model| model.set_preedit(Some(Preedit::new("pending", 7))));
            build(&mut scoped, 0.1, true, true, false);
            assert_eq!(scoped.router.focused(), Some(original));
            assert!(editor.focused());
            assert!(
                editor.with(|model| model.preedit().is_some()),
                "entry cannot blur an editor before a valid explicit request wins"
            );
            assert_eq!(
                scoped.ime_state().surrounding.as_ref().unwrap().0,
                "committed"
            );
            build(&mut scoped, 0.2, true, false, false);
            assert_eq!(
                scoped.router.focused(),
                Some(original),
                "entry is consumed even when explicit focus wins"
            );
            assert!(editor.with(|model| model.preedit().is_some()));
            build(&mut scoped, 0.3, false, false, false);
            build(&mut scoped, 0.4, true, false, false);
            let destination = scoped.reconciler.resolve(&entry).unwrap();
            assert_eq!(scoped.router.focused(), Some(destination));
            assert!(!editor.focused());
            assert!(editor.with(|model| model.preedit().is_none()));
            assert_eq!(editor.with(|model| model.value().text.clone()), "committed");
            assert!(scoped.reconciler.editor(destination).unwrap().focused());
            assert_eq!(scoped.ime_state().surrounding.as_ref().unwrap().0, "");
            build(&mut scoped, 0.5, false, false, false);
            assert_eq!(scoped.router.focused(), Some(original));
            assert!(editor.focused());
            assert_eq!(
                scoped.ime_state().surrounding.as_ref().unwrap().0,
                "committed"
            );
            build(&mut scoped, 0.6, true, false, false);
            build(&mut scoped, 0.7, false, false, true);
            assert_eq!(
                scoped.router.focused(),
                None,
                "removal cannot restore a held editor"
            );
            assert!(!scoped.ime_state().enabled);
        }

        {
            let mut secure = lane("");
            let field = |revealed: bool| {
                move |_cx: &mut ui_core::Cx<'_>| {
                    ui_core::TextInput::new()
                        .key("secret")
                        .text_value("a汉e\u{301}👩‍💻")
                        .password(true)
                        .obscured(!revealed)
                        .width(220.0)
                        .height(40.0)
                        .into()
                }
            };
            secure.build((240, 80), 1.0, 0.0, 0.0, None, field(false));
            let owner = secure.reconciler.root().unwrap();
            let editor = secure.reconciler.editor(owner).unwrap();
            assert_eq!(
                secure
                    .surface
                    .text_primitive(owner)
                    .unwrap()
                    .block
                    .flatten()
                    .0,
                "••••"
            );
            secure.router.focus(&secure.reconciler, owner);
            secure.native_focused = true;
            secure.invalidate_layout();
            secure.build((240, 80), 1.0, 0.1, 0.1, None, field(false));
            assert!(secure.ime_state().enabled);
            assert!(secure.ime_state().hidden && secure.ime_state().sensitive);
            assert!(secure.ime_state().surrounding.is_none());
            let projection = editor.committed_display();
            let primitive = secure.current_editor_text(owner, &editor).unwrap();
            let source = ui_core::TextPosition::new(7, ui_core::TextAffinity::Upstream);
            let caret = secure
                .surface
                .text()
                .borrow_mut()
                .caret_rect(&primitive, projection.to_display(source), 1.0)
                .unwrap();
            let hit = secure
                .editor_pointer_position(owner, caret.center(), 1.0)
                .unwrap();
            assert_eq!(hit.offset, source.offset);
            editor.update(|model| model.set_selection(ui_core::TextSelection::new(1, 7)));
            let held = editor.with(|model| model.value().clone());
            let stamp = editor.stamp(owner);
            let generation = secure.ime_state().reset_generation;
            secure.build((240, 80), 1.0, 0.2, 0.1, None, field(true));
            assert_eq!(editor.with(|model| model.value().clone()), held);
            assert!(editor.same_binding(&secure.reconciler.editor(owner).unwrap()));
            assert_ne!(editor.stamp(owner), stamp);
            assert!(!secure.ime_state().hidden && secure.ime_state().sensitive);
            assert!(secure.ime_state().surrounding.is_none());
            assert_eq!(secure.ime_state().reset_generation, generation + 1);
            assert!(secure.output.take_clipboard().is_empty());
            secure.handle(&Event::Modifiers(ui_core::Modifiers {
                ctrl: true,
                ..Default::default()
            }));
            for key in [ui_core::Key::Char('c'), ui_core::Key::Char('x')] {
                assert!(
                    secure.editor_clipboard(
                        editor
                            .command_for_key(key, secure.router.modifiers())
                            .unwrap(),
                        &editor
                    )
                );
            }
            assert_eq!(editor.with(|model| model.value().clone()), held);
            assert!(secure.output.take_clipboard().is_empty());
            secure.build((240, 80), 1.0, 0.3, 0.1, None, field(true));
            assert_eq!(secure.ime_state().reset_generation, generation + 1);
        }

        {
            use ui_core::input::ime::{ImeUpdate, TextInput};
            let mut frame = lane("");
            let model = Signal::new(frame.signals(), Id::str("session/editor"), || {
                TextEditor::new("")
            });
            let field = |_cx: &mut ui_core::Cx<'_>| {
                View::text_input()
                    .editor(model.clone())
                    .width(180.0)
                    .height(40.0)
                    .into()
            };
            frame.build((240, 80), 1.0, 0.0, 0.0, None, field);
            let owner = frame.reconciler.root().unwrap();
            frame.router.focus(&frame.reconciler, owner);
            frame.native_focused = true;
            frame.invalidate_layout();
            frame.build((240, 80), 1.0, 0.1, 0.1, None, field);
            let session = frame.ime_state().session.unwrap();
            let commit = |session, text: &str| {
                TextInput::Ime(ImeUpdate {
                    commit: Some(text.into()),
                    ..Default::default()
                })
                .event(Some(session))
            };
            frame.handle(&TextInput::Text("unowned".into()).event(None));
            assert_eq!(
                model.get().value().text,
                "",
                "unowned native input cannot acquire a later focus"
            );
            frame.handle(&commit(session, "甲"));
            frame.handle(&commit(session, "乙"));
            assert_eq!(
                model.get().value().text,
                "甲乙",
                "valid queued transactions share a session"
            );
            frame.handle(&TextInput::Text("a".into()).event(Some(session)));
            assert_eq!(model.get().value().text, "甲乙a");
            model.update(|model| {
                model.set_text("external");
            });
            frame.handle(&commit(session, "late"));
            assert_eq!(
                model.get().value().text,
                "external",
                "external replacement invalidates pending input before a build"
            );
            frame.build((240, 80), 1.0, 0.2, 0.1, None, field);
            let replaced = frame.ime_state().session.unwrap();
            assert_ne!(replaced, session);
            frame.handle(&commit(replaced, "!"));
            assert!(model.get().value().text.contains('!'));
            let other_model = Signal::new(frame.signals(), Id::str("session/other"), || {
                TextEditor::new("other")
            });
            let other_field = |_cx: &mut ui_core::Cx<'_>| {
                View::text_input()
                    .editor(other_model.clone())
                    .width(180.0)
                    .height(40.0)
                    .into()
            };
            frame.invalidate_build();
            frame.build((240, 80), 1.0, 0.3, 0.1, None, other_field);
            let other_session = frame.ime_state().session.unwrap();
            assert_ne!(other_session, replaced);
            frame.handle(&commit(replaced, "wrong editor"));
            assert_eq!(
                other_model.get().value().text,
                "other",
                "same node with a new model has a new session"
            );
            other_model.update(|model| {
                model.set_selection(ui_core::TextSelection::collapsed(0));
            });
            frame.handle(&commit(other_session, "wrong selection"));
            assert_eq!(other_model.get().value().text, "other");
            frame.build((240, 80), 1.0, 0.4, 0.1, None, other_field);
            let focused_session = frame.ime_state().session.unwrap();
            frame.handle(&Event::Focused(false));
            frame.handle(&Event::Focused(true));
            frame.build((240, 80), 1.0, 0.5, 0.1, None, other_field);
            assert_ne!(frame.ime_state().session, Some(focused_session));
            frame.handle(&commit(focused_session, "old native focus"));
            assert_eq!(other_model.get().value().text, "other");
            let before_block = frame.ime_state().session.unwrap();
            frame.set_blocked(true);
            frame.set_blocked(false);
            frame.build((240, 80), 1.0, 0.6, 0.1, None, other_field);
            frame.handle(&commit(before_block, "old modal session"));
            assert_eq!(other_model.get().value().text, "other");
            let current = frame.ime_state().session.unwrap();
            frame.handle(&Event::PointerPressed {
                pos: Point::new(220.0, 70.0),
                button: ui_core::PointerButton::Primary,
            });
            assert_eq!(frame.router.focused(), None);
            frame.handle(&commit(current, "old logical focus"));
            assert_eq!(other_model.get().value().text, "other");
        }

        {
            let mut preview = lane("");
            let mutations = Rc::new(RefCell::new(0));
            let field = |_cx: &mut ui_core::Cx<'_>| {
                let filtered = Rc::clone(&mutations);
                let notified = Rc::clone(&mutations);
                View::text_input()
                    .multiline(true)
                    .text_value("one two three\r\nfour\r\n")
                    .width(220.0)
                    .height(100.0)
                    .input_filter(move |_| {
                        *filtered.borrow_mut() += 1;
                        EditDecision::Accept
                    })
                    .on_input(move |_| *notified.borrow_mut() += 1)
                    .into()
            };
            preview.build((240, 120), 1.0, 0.0, 0.0, None, field);
            let owner = preview.reconciler.root().unwrap();
            let editor = preview.reconciler.editor(owner).unwrap();
            let point = |preview: &TemplateFrame, offset| {
                let text = preview.surface.text_primitive(owner).unwrap();
                preview
                    .surface
                    .text()
                    .borrow_mut()
                    .caret_rect(text, offset, 1.0)
                    .unwrap()
                    .center()
            };
            let origin = point(&preview, 5);
            for now in [1.0, 1.1] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                if now == 1.1 {
                    assert_eq!(editor.with(|editor| editor.value().selection.range()), 4..7);
                    preview.handle_at(
                        &Event::PointerMoved {
                            pos: point(&preview, 10),
                        },
                        now,
                    );
                    assert_eq!(
                        editor.with(|editor| editor.value().selection.range()),
                        4..13
                    );
                    preview.handle_at(
                        &Event::PointerMoved {
                            pos: point(&preview, 1),
                        },
                        now,
                    );
                    assert_eq!(
                        editor.with(|editor| editor.value().selection),
                        ui_core::TextSelection::new(
                            ui_core::TextPosition::new(7, ui_core::TextAffinity::Upstream),
                            0
                        )
                    );
                }
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            for (now, count, expected) in [
                (2.0, 1, 5..5),
                (2.1, 2, 4..7),
                (2.2, 3, 0..15),
                (2.3, 4, 0..15),
            ] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                assert_eq!(preview.router.press_clicks(), count);
                assert_eq!(
                    editor.with(|editor| editor.value().selection.range()),
                    expected
                );
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            preview.handle_at(
                &Event::PointerPressed {
                    pos: origin,
                    button: ui_core::PointerButton::Primary,
                },
                2.4,
            );
            preview.handle_at(
                &Event::PointerMoved {
                    pos: point(&preview, 16),
                },
                2.41,
            );
            assert_eq!(
                editor.with(|editor| editor.value().selection.range()),
                0..21
            );
            preview.handle_at(&Event::PointerCancelled, 2.42);
            let anchor = ui_core::TextPosition::new(16, ui_core::TextAffinity::Upstream);
            editor.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(anchor)));
            preview.handle_at(
                &Event::Modifiers(ui_core::Modifiers {
                    shift: true,
                    ..Default::default()
                }),
                3.0,
            );
            for now in [3.0, 3.1, 3.2] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                assert_eq!(
                    editor.with(|editor| editor.value().selection),
                    ui_core::TextSelection::new(anchor, 5)
                );
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            preview.handle_at(&Event::Modifiers(Default::default()), 3.3);
            editor.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(0)));
            preview.handle_at(
                &Event::PointerPressed {
                    pos: origin,
                    button: ui_core::PointerButton::Primary,
                },
                3.4,
            );
            assert_eq!(
                preview.router.press_clicks(),
                1,
                "an external revision ends the burst"
            );
            preview.handle_at(
                &Event::PointerReleased {
                    pos: origin,
                    button: ui_core::PointerButton::Primary,
                },
                3.41,
            );
            editor
                .update(|editor| editor.set_preedit(Some(Preedit::new("provisional display", 3))));
            preview.build((240, 120), 1.0, 3.42, 0.0, None, field);
            preview.handle_at(
                &Event::PointerPressed {
                    pos: origin,
                    button: ui_core::PointerButton::Primary,
                },
                3.43,
            );
            assert!(editor.with(|editor| editor.preedit().is_none()));
            assert_eq!(editor.with(|editor| editor.value().selection.range()), 5..5);
            preview.handle_at(&Event::PointerCancelled, 3.44);
            for (value, offset, expected) in
                [("one two three\r\nfour\r\n", 21, 21..21), ("", 0, 0..0)]
            {
                editor.update(|editor| editor.set_text(value));
                preview.build((240, 120), 1.0, 4.0, 0.0, None, field);
                let position = point(&preview, offset);
                for now in [4.0, 4.1, 4.2] {
                    preview.handle_at(
                        &Event::PointerPressed {
                            pos: position,
                            button: ui_core::PointerButton::Primary,
                        },
                        now,
                    );
                    preview.handle_at(
                        &Event::PointerReleased {
                            pos: position,
                            button: ui_core::PointerButton::Primary,
                        },
                        now + 0.01,
                    );
                }
                assert_eq!(
                    editor.with(|editor| editor.value().selection.range()),
                    expected
                );
            }
            editor.update(|editor| editor.set_text("aaaaaaaaaaaaaaa"));
            preview.build((240, 120), 1.0, 5.0, 0.0, None, field);
            let origin = point(&preview, 5);
            editor.update(|editor| editor.set_text("bb cc"));
            for now in [5.0, 5.1] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: origin,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            assert_eq!(
                editor.with(|editor| editor.value().selection.range()),
                3..5,
                "pointer hits must use committed text before the next paint"
            );
            assert_eq!(
                *mutations.borrow(),
                0,
                "pointer selection must not filter or notify"
            );
            editor.update(|editor| editor.step_history(false));
            assert_eq!(
                editor.with(|editor| editor.value().text.clone()),
                "aaaaaaaaaaaaaaa",
                "selection must not add undo history after an external text edit"
            );
            preview.routing_changed = false;
            preview.build((240, 120), 1.0, 5.2, 0.0, None, |_cx| {
                View::text_input().width(100.0).height(40.0).into()
            });
            let position = point(&preview, 2);
            for now in [5.3, 5.4, 5.5] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: position,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: position,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            assert_eq!(
                editor.with(|editor| editor.value().selection.range()),
                0..15,
                "single-line triple-click selects the whole buffer"
            );
            let rebound = Signal::new(preview.signals(), Id::str("click-rebound"), || {
                TextEditor::new("replacement")
            });
            preview.routing_changed = false;
            preview.build((240, 120), 1.0, 5.52, 0.0, None, |_cx| {
                View::text_input()
                    .width(100.0)
                    .height(40.0)
                    .editor(rebound.clone())
                    .into()
            });
            preview.handle_at(
                &Event::PointerPressed {
                    pos: position,
                    button: ui_core::PointerButton::Primary,
                },
                5.6,
            );
            assert_eq!(
                preview.router.press_clicks(),
                1,
                "a new mounted binding ends the burst"
            );
            assert!(rebound.with(|editor| editor.value().selection.is_collapsed()));
            preview.handle_at(
                &Event::PointerReleased {
                    pos: position,
                    button: ui_core::PointerButton::Primary,
                },
                5.61,
            );
            preview.routing_changed = false;
            let counts = Rc::new(RefCell::new(Vec::new()));
            preview.build((240, 120), 1.0, 5.7, 0.0, None, |_cx| {
                let recorded = Rc::clone(&counts);
                View::column()
                    .child(View::text_input().width(100.0).height(40.0))
                    .child(
                        View::column()
                            .width(100.0)
                            .height(40.0)
                            .on(ui_core::input::handlers::EventKind::Click, move |event| {
                                recorded.borrow_mut().push(event.clicks)
                            }),
                    )
                    .into()
            });
            let children = preview
                .reconciler
                .node(preview.reconciler.root().unwrap())
                .unwrap()
                .children
                .clone();
            let position = preview
                .reconciler
                .node(children[0])
                .unwrap()
                .visual_rect()
                .center();
            preview.handle_at(
                &Event::PointerPressed {
                    pos: position,
                    button: ui_core::PointerButton::Primary,
                },
                6.0,
            );
            preview.handle_at(
                &Event::PointerReleased {
                    pos: position,
                    button: ui_core::PointerButton::Primary,
                },
                6.01,
            );
            let position = preview
                .reconciler
                .node(children[1])
                .unwrap()
                .visual_rect()
                .center();
            for now in [6.1, 6.2] {
                preview.handle_at(
                    &Event::PointerPressed {
                        pos: position,
                        button: ui_core::PointerButton::Primary,
                    },
                    now,
                );
                preview.handle_at(
                    &Event::PointerReleased {
                        pos: position,
                        button: ui_core::PointerButton::Primary,
                    },
                    now + 0.01,
                );
            }
            assert_eq!(
                *counts.borrow(),
                [1, 2],
                "leaving an editor must not erase the next control's live press"
            );
        }

        for (multiline, scale) in [(false, 1.0), (true, 1.5)] {
            let mut preview = lane("");
            let field = |_cx: &mut ui_core::Cx<'_>| {
                View::text_input()
                    .placeholder("Placeholder beyond the narrow viewport")
                    .multiline(multiline)
                    .width(120.0)
                    .height(50.0)
                    .padding(8.0)
                    .into()
            };
            preview.build((240, 80), scale, 0.0, 0.0, None, field);
            let owner = preview.reconciler.root().unwrap();
            let origin = preview.surface.text_primitive(owner).unwrap().origin;
            preview.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Tab,
            });
            preview.build((240, 80), scale, 0.1, 0.1, None, field);
            assert_eq!(preview.router.focused(), Some(owner));
            assert_eq!(
                preview.surface.text_primitive(owner).unwrap().origin,
                origin,
                "focus must not reposition the placeholder"
            );
            let rect = preview.ime_state().cursor.unwrap();
            assert!(rect.min_x() >= 8.0 && rect.max_x() <= 112.0);
            let editor = preview.reconciler.editor(owner).unwrap();
            let long = "abcdefghij ".repeat(30);
            editor.update(|editor| {
                editor.set_text(long.clone());
                editor.set_selection(ui_core::TextSelection::collapsed(long.len()));
            });
            preview.build((240, 80), scale, 0.2, 0.1, None, field);
            let scrolled = preview.editor_offsets[&owner].offset();
            assert!(scrolled.x > 0.0 || scrolled.y > 0.0);
            preview.handle(&ui_core::Event::PointerPressed {
                pos: Point::new(200.0, 70.0),
                button: ui_core::PointerButton::Primary,
            });
            editor.update(|editor| editor.set_text(""));
            preview.build((240, 80), scale, 0.3, 0.1, None, field);
            assert_eq!(preview.router.focused(), None);
            assert_eq!(
                preview.surface.text_primitive(owner).unwrap().origin,
                origin
            );
            preview.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Tab,
            });
            preview.build((240, 80), scale, 0.4, 0.1, None, field);
            assert_eq!(
                preview.surface.text_primitive(owner).unwrap().origin,
                origin
            );
        }

        let mut lane = lane("");
        let model = Signal::new(lane.signals(), Id::str("editor-model"), || {
            TextEditor::new("张")
        });
        let notified = Rc::new(RefCell::new(Vec::new()));
        let filters = Rc::new(RefCell::new(Vec::new()));
        let view = |cx: &mut ui_core::Cx<'_>| {
            let notified = Rc::clone(&notified);
            let filters = Rc::clone(&filters);
            cx.request_focus(Id::str("editor"));
            View::text_input()
                .node_id(Id::str("editor"))
                .width(180.0)
                .height(40.0)
                .editor(model.clone())
                .input_filter(move |proposal| {
                    filters.borrow_mut().push(proposal.after.text.clone());
                    if proposal
                        .after
                        .text
                        .chars()
                        .all(|character| ('\u{4e00}'..='\u{9fff}').contains(&character))
                    {
                        EditDecision::Accept
                    } else {
                        EditDecision::Reject
                    }
                })
                .on_input(move |value| notified.borrow_mut().push(value))
                .into()
        };
        lane.build((240, 80), 1.0, 0.0, 0.0, None, view);
        assert!(lane.ime_state().enabled);
        assert_eq!(lane.ime_state().surrounding, Some(("张".into(), 3, 3)));
        assert!(
            lane.handle(&ui_core::Event::Ime(ui_core::input::ime::ImeUpdate {
                preedit: Some(Preedit::new("shang", 5)),
                ..Default::default()
            }))
        );
        lane.build((240, 80), 1.0, 0.1, 0.1, None, view);
        assert_eq!(model.peek().value().text, "张");
        assert_eq!(lane.ime_state().surrounding, Some(("张".into(), 3, 3)));
        assert!(notified.borrow().is_empty());
        assert!(filters.borrow().is_empty());
        let owner = lane.router.focused().unwrap();
        let primitive = lane.surface.text_primitive(owner).unwrap();
        assert_eq!(primitive.block.runs[0].text, "张shang");
        assert_eq!(primitive.composing, Some(3..8));
        assert!(
            lane.handle(&ui_core::Event::Ime(ui_core::input::ime::ImeUpdate {
                commit: Some("尚".into()),
                ..Default::default()
            }))
        );
        lane.build((240, 80), 1.0, 0.2, 0.1, None, view);
        assert_eq!(&*notified.borrow(), &["张尚"]);
        assert_eq!(lane.ime_state().surrounding, Some(("张尚".into(), 6, 6)));
        assert_eq!(lane.surface.text_primitive(owner).unwrap().composing, None);
        let generation = lane.ime_state().reset_generation;
        lane.handle(&ui_core::Event::Ime(ui_core::input::ime::ImeUpdate {
            preedit: Some(Preedit::new("wang", 4)),
            ..Default::default()
        }));
        lane.build((240, 80), 1.0, 0.25, 0.05, None, view);
        assert_eq!(lane.ime_state().reset_generation, generation);
        model.update(|editor| {
            editor.set_text("王");
        });
        assert!(
            lane.has_pending_update(),
            "a bound model without a build reader still schedules its node"
        );
        lane.build((240, 80), 1.0, 0.3, 0.1, None, view);
        assert_eq!(lane.ime_state().surrounding, Some(("王".into(), 3, 3)));
        assert_eq!(lane.ime_state().reset_generation, generation + 1);
        assert_eq!(lane.surface.text_primitive(owner).unwrap().composing, None);
        lane.build((240, 80), 1.0, 0.32, 0.02, None, view);
        assert_eq!(lane.ime_state().reset_generation, generation + 1);
        assert_eq!(
            notified.borrow().len(),
            1,
            "external writes do not echo as user input"
        );

        let local = |_cx: &mut ui_core::Cx<'_>| {
            View::text_input()
                .node_id(Id::str("editor"))
                .text_value("初")
                .width(180.0)
                .height(40.0)
                .into()
        };
        lane.build((240, 80), 1.0, 0.4, 0.1, None, local);
        assert_eq!(lane.ime_state().reset_generation, generation + 2);
        lane.handle(&ui_core::Event::Text("始".into()));
        lane.build((240, 80), 1.0, 0.5, 0.1, None, local);
        let editor = lane.reconciler.editor(owner).unwrap();
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "初始");
        let held = ui_core::TextSelection::new(
            ui_core::TextPosition::new(6, ui_core::TextAffinity::Upstream),
            3,
        );
        editor.update(|editor| editor.set_selection(held));
        lane.build((240, 80), 1.0, 0.51, 0.01, None, |cx| {
            cx.edit_input_detached(Id::str("editor"), 0..0, "甲");
            local(cx)
        });
        assert_eq!(
            editor.with(|editor| editor.value().selection),
            ui_core::TextSelection::new(
                ui_core::TextPosition::new(9, ui_core::TextAffinity::Upstream),
                6,
            ),
        );
        editor.update(|editor| editor.step_history(false));
        assert_eq!(editor.with(|editor| editor.value().selection), held);
        lane.invalidate_layout();
        lane.build((240, 80), 1.0, 0.52, 0.02, None, local);
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "初始");
        assert_eq!(lane.router.focused(), Some(owner));
        lane.build((240, 80), 1.0, 0.55, 0.05, None, |cx| {
            cx.edit_input(Id::str("editor"), 0..3, "开", 3);
            cx.edit_input(Id::str("editor"), 0..3, "错", 3);
            local(cx)
        });
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "开始");
        assert_eq!(
            lane.edit_results
                .iter()
                .map(|result| result.status)
                .collect::<Vec<_>>(),
            vec![
                ui_core::input::edit::InputEditStatus::Applied,
                ui_core::input::edit::InputEditStatus::Superseded,
            ]
        );
        editor.update(|editor| editor.set_selection(ui_core::TextSelection::new(3, 0)));
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        let revision = editor.with(|editor| editor.revision());
        for key in ['c', 'x'] {
            assert!(lane.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Char(key),
            }));
            assert_eq!(
                lane.take_copies(),
                vec![crate::clipboard::ClipboardCommand::Copy {
                    content: crate::clipboard::ClipboardContent::Text("开".into()),
                    kind: crate::clipboard::ClipboardKind::Selection,
                }]
            );
            if key == 'c' {
                assert_eq!(editor.with(|editor| editor.revision()), revision);
            }
        }
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "始");
        assert!(lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Char('z'),
        }));
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "开始");
        let paste_request = |lane: &mut TemplateFrame| {
            assert!(lane.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Char('v'),
            }));
            match lane.take_copies().as_slice() {
                [crate::clipboard::ClipboardCommand::ReadText { request }] => *request,
                commands => panic!("unexpected clipboard commands: {commands:?}"),
            }
        };
        let request = paste_request(&mut lane);
        assert!(lane.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("粘贴".into())),
        }));
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "粘贴始");
        assert!(!lane.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("重复".into())),
        }));
        for (modifiers, key) in [
            (
                ui_core::Modifiers {
                    ctrl: true,
                    shift: true,
                    ..Default::default()
                },
                ui_core::Key::Char('V'),
            ),
            (
                ui_core::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                ui_core::Key::Insert,
            ),
        ] {
            editor.update(|editor| {
                editor.set_text("开始");
                editor.set_selection(ui_core::TextSelection::new(0, 3));
            });
            lane.handle(&ui_core::Event::Modifiers(modifiers));
            assert!(lane.handle(&ui_core::Event::KeyPressed { key }));
            let request = match lane.take_copies().as_slice() {
                [crate::clipboard::ClipboardCommand::ReadText { request }] => *request,
                commands => panic!("paste chord {modifiers:?}+{key:?} emitted {commands:?}"),
            };
            lane.handle(&ui_core::Event::ClipboardRead {
                request,
                result: Ok(Some("粘贴".into())),
            });
            assert_eq!(editor.with(|editor| editor.value().text.clone()), "粘贴始");
        }
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        editor.update(|editor| editor.set_selection(ui_core::TextSelection::new(0, 6)));
        for result in [
            Ok(None),
            Ok(Some(String::new())),
            Err(crate::clipboard::ClipboardReadError::Timeout),
        ] {
            let request = paste_request(&mut lane);
            lane.handle(&ui_core::Event::ClipboardRead { request, result });
            assert_eq!(editor.with(|editor| editor.value().text.clone()), "粘贴始");
        }
        let request = paste_request(&mut lane);
        editor.update(|editor| editor.set_text("新内容"));
        lane.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("过期".into())),
        });
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "新内容");
        let request = paste_request(&mut lane);
        lane.handle(&ui_core::Event::Focused(false));
        lane.handle(&ui_core::Event::Focused(true));
        lane.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("过期会话".into())),
        });
        assert_eq!(editor.with(|editor| editor.value().text.clone()), "新内容");
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        let request = paste_request(&mut lane);
        lane.build((240, 80), 1.0, 0.555, 0.005, None, |_| View::empty());
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.56, 0.01, None, |cx| {
            cx.request_focus(Id::str("other-editor"));
            View::text_input()
                .node_id(Id::str("other-editor"))
                .text_value("另一个")
                .width(180.0)
                .height(40.0)
                .into()
        });
        lane.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("误投".into())),
        });
        let other = lane
            .reconciler
            .editor(lane.router.focused().unwrap())
            .unwrap();
        assert_eq!(other.with(|editor| editor.value().text.clone()), "另一个");
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        let owner = lane.router.focused().unwrap();
        let long = "长文本 abcdefghijklmnopqrstuvwxyz ".repeat(12);
        other.update(|editor| {
            editor.set_text(&long);
            editor.set_selection(ui_core::TextSelection::collapsed(long.len()));
        });
        let field = |width| {
            move |_cx: &mut ui_core::Cx<'_>| {
                View::text_input()
                    .node_id(Id::str("other-editor"))
                    .width(width)
                    .height(40.0)
                    .padding(8.0)
                    .into()
            }
        };
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.57, 0.01, None, field(180.0));
        let viewport = lane.reconciler.node(owner).unwrap().visual_rect();
        let inset = ui_core::layout::engine::LayoutStore::view(&lane.reconciler, owner)
            .unwrap()
            .used_inset;
        let left = viewport.min_x() + inset.left;
        let right = viewport.max_x() - inset.right;
        let rect = lane.ime_state().cursor.unwrap();
        assert!(
            rect.min_x() >= left - 0.01 && rect.max_x() <= right + 0.01,
            "the active caret must stay in the input content box: {rect:?}"
        );
        assert!(lane.editor_offsets[&owner].offset().x > 0.0);
        assert!(lane.surface.resolved().clips.iter().any(|clip| {
            (clip.rect.min_x() - left).abs() < 0.01 && (clip.rect.max_x() - right).abs() < 0.01
        }));
        let text = lane.surface.text_primitive(owner).unwrap();
        let click = Point::new(left + 32.0, rect.center().y);
        let expected = lane.surface.text().borrow_mut().index_at(text, click, 1.0);
        assert!(expected > 0 && expected < long.len());
        lane.handle(&ui_core::Event::PointerPressed {
            pos: click,
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            expected
        );
        lane.handle(&ui_core::Event::PointerReleased {
            pos: click,
            button: ui_core::PointerButton::Primary,
        });
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Home,
        });
        lane.build((240, 80), 1.0, 0.58, 0.01, None, field(180.0));
        assert!(lane.editor_offsets[&owner].offset().x <= 0.0);
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::End,
        });
        lane.build((240, 80), 1.0, 0.59, 0.01, None, field(180.0));
        assert!(lane.editor_offsets[&owner].offset().x > 0.0);
        let offset = lane.editor_offsets[&owner].offset().x;
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.591, 0.001, None, field(120.0));
        assert!(lane.editor_offsets[&owner].offset().x > offset);
        lane.build((240, 80), 1.0, 0.592, 0.001, None, field(180.0));
        assert!((lane.editor_offsets[&owner].offset().x - offset).abs() < 0.01);
        other.update(|editor| editor.set_text("另一个"));
        lane.build((240, 80), 1.0, 0.595, 0.003, None, field(180.0));
        assert!(lane.editor_offsets[&owner].offset().x <= 0.0);
        let multiline = |_cx: &mut ui_core::Cx<'_>| {
            View::text_input()
                .node_id(Id::str("other-editor"))
                .multiline(true)
                .width(180.0)
                .height(40.0)
                .padding(8.0)
                .into()
        };
        other.update(|editor| {
            editor.set_text("abcdefghij\nx\nabcdefghij\n");
            editor.set_selection(ui_core::TextSelection::collapsed(8));
        });
        lane.build((240, 80), 1.0, 0.596, 0.001, None, multiline);
        for expected in [12, 21] {
            assert!(lane.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Down
            }));
            lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
            assert_eq!(
                other.with(|editor| editor.value().selection.caret.offset),
                expected
            );
        }
        assert!(lane.editor_offsets[&owner].offset().y > 0.0);
        let bounds = lane.reconciler.node(owner).unwrap().visual_rect();
        let caret = lane.ime_state().cursor.unwrap();
        assert!(
            caret.min_y() >= bounds.min_y() + 8.0 - 0.01
                && caret.max_y() <= bounds.max_y() - 8.0 + 0.01,
            "{caret:?} outside {bounds:?}"
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Up,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::new(21, 12).with_affinity(ui_core::TextAffinity::Upstream)
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        other.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(24)));
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let last = lane.ime_state().cursor.unwrap();
        let primitive = lane.surface.text_primitive(owner).unwrap();
        let lines = &primitive.layout.as_ref().unwrap().lines;
        assert_eq!(lines.len(), 4);
        assert_eq!(lines.last().unwrap().range(), 24..24);
        assert!((last.min_y() - primitive.origin.y - lines.last().unwrap().y).abs() < 0.01);
        assert!(last.max_y() <= bounds.max_y() - 8.0 + 0.01);
        let line_height = lines[0].height;
        let paged = |_cx: &mut ui_core::Cx<'_>| {
            View::text_input()
                .node_id(Id::str("other-editor"))
                .multiline(true)
                .width(180.0)
                .height(line_height * 2.0)
                .padding(8.0)
                .into()
        };
        let page_text = "abcdefghij\nabcdefghij\nx\nabcdefghij\nabcdefghij\nabcdefghij\n";
        other.update(|editor| {
            editor.set_text(page_text);
            editor.set_selection(ui_core::TextSelection::collapsed(8));
        });
        lane.routing_changed = false;
        lane.build((240, 120), 1.0, 0.596, 0.0, None, paged);
        assert!(
            (lane.editor_offsets[&owner].size.h - line_height * 2.0).abs() < 0.1,
            "the page uses the content height, excluding padding"
        );
        assert!(lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::PageDown
        }));
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            23
        );
        lane.build((240, 120), 1.0, 0.596, 0.0, None, paged);
        assert!(lane.editor_offsets[&owner].offset().y > 0.0);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::PageDown,
        });
        let selection = other.with(|editor| editor.value().selection);
        assert_eq!((selection.anchor.offset, selection.caret.offset), (23, 43));
        lane.build((240, 120), 1.0, 0.596, 0.0, None, paged);
        let caret = lane.ime_state().cursor.unwrap();
        let bounds = lane.reconciler.node(owner).unwrap().visual_rect();
        assert!(caret.max_y() <= bounds.max_y() - 8.0 + 0.01);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::PageUp,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            23
        );
        lane.build((240, 120), 1.0, 0.596, 0.0, None, paged);
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::PageUp,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            8
        );
        let anchor = ui_core::TextPosition::new(23, ui_core::TextAffinity::Upstream);
        other.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(anchor)));
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::PageDown,
        });
        assert_eq!(other.with(|editor| editor.value().selection.anchor), anchor);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        for (key, boundary) in [
            (ui_core::Key::PageUp, 0),
            (ui_core::Key::PageDown, page_text.len()),
        ] {
            other
                .update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(boundary)));
            lane.build((240, 120), 1.0, 0.596, 0.0, None, paged);
            lane.handle(&ui_core::Event::KeyPressed { key });
            assert_eq!(
                other.with(|editor| editor.value().selection.caret.offset),
                boundary
            );
        }
        assert_eq!(other.with(|editor| editor.value().text.clone()), page_text);
        other.update(|editor| {
            editor.set_text("abcdefghij\nx\nabcdefghij\n");
            editor.set_selection(ui_core::TextSelection::collapsed(24));
        });
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        assert!(lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Enter
        }));
        assert_eq!(
            other.with(|editor| editor.value().text.clone()),
            "abcdefghij\nx\nabcdefghij\n\n"
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Char('z'),
        });
        assert_eq!(
            other.with(|editor| editor.value().text.clone()),
            "abcdefghij\nx\nabcdefghij\n"
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        other.update(|editor| {
            editor.set_text("abcdefghijklmnopqrstuvwxyz".repeat(12));
            editor.set_selection(ui_core::TextSelection::collapsed(0));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let primitive = lane.surface.text_primitive(owner).unwrap();
        let layout = primitive.layout.as_ref().unwrap();
        assert!(
            layout.lines.len() > 1,
            "multiline input must emergency-wrap long words"
        );
        assert!(
            layout
                .lines
                .iter()
                .all(|line| line.width <= primitive.max_width + 0.01)
        );
        for (rule, wraps) in [
            ("overflow-wrap: normal", false),
            ("overflow-wrap: anywhere", true),
            ("overflow-wrap: break-word; white-space: nowrap", false),
            ("word-wrap: break-word", true),
            ("word-wrap: var(--wrap, break-word)", true),
        ] {
            let mut configured = self::lane(&format!(
                ".edit {{ {rule}; width: 120px; height: 50px; padding: 8px; }}"
            ));
            configured.build((240, 100), 1.0, 0.0, 0.0, None, |_| {
                View::text_input()
                    .class("edit")
                    .multiline(true)
                    .text_value("abcdefghijklmnopqrstuvwxyz".repeat(12))
                    .into()
            });
            let owner = configured.reconciler.root().unwrap();
            let text = configured.surface.text_primitive(owner).unwrap();
            assert_eq!(
                text.layout.as_ref().unwrap().lines.len() > 1,
                wraps,
                "{rule}: policy={:?} width={}",
                text.block.overflow_wrap,
                text.max_width
            );
        }
        let mut unwrapped =
            self::lane(".edit { white-space: nowrap; width: 120px; height: 50px; }");
        unwrapped.build((240, 100), 1.0, 0.0, 0.0, None, |cx| {
            cx.request_focus(Id::str("unwrapped-editor"));
            View::text_input()
                .node_id(Id::str("unwrapped-editor"))
                .class("edit")
                .multiline(true)
                .text_value("x")
                .into()
        });
        unwrapped.handle(&ui_core::Event::Text("word ".repeat(30)));
        unwrapped.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Home,
        });
        assert_eq!(
            unwrapped
                .reconciler
                .editor(unwrapped.router.focused().unwrap())
                .unwrap()
                .with(|editor| editor.value().selection.caret.offset),
            0,
            "same-burst navigation preserves the resolved nowrap policy"
        );
        other.update(|editor| {
            editor.set_text("word word word word word word word word");
            editor.set_selection(ui_core::TextSelection::collapsed(0));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let primitive = lane.surface.text_primitive(owner).unwrap();
        let lines = &primitive.layout.as_ref().unwrap().lines;
        assert!(lines.len() > 1);
        let next_line = lines[1].range();
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Down,
        });
        let caret = other.with(|editor| editor.value().selection.caret);
        assert!(next_line.contains(&caret.offset));
        other.update(|editor| {
            editor.set_text("一二三四五六七八九十".repeat(4));
            editor.set_selection(ui_core::TextSelection::collapsed(3));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let primitive = lane.surface.text_primitive(owner).unwrap();
        let lines = &primitive.layout.as_ref().unwrap().lines;
        let first_end = lines[0].range().end;
        assert_eq!(first_end, lines[1].range().start);
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::End,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.position()),
            ui_core::TextPosition::new(first_end, ui_core::TextAffinity::Upstream)
        );
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let upstream = lane.ime_state().cursor.unwrap();
        let text = lane.surface.text_primitive(owner).unwrap();
        let index = text.caret.unwrap();
        assert_eq!(index.affinity, ui_core::TextAffinity::Upstream);
        let painted = lane
            .surface
            .text()
            .borrow_mut()
            .caret_rect(
                text,
                ui_core::TextPosition::new(index.offset, index.affinity),
                1.0,
            )
            .unwrap();
        assert_eq!(painted, upstream);
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Home,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            0
        );
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::End,
        });
        let anchor = other.with(|editor| editor.value().selection.caret);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Down,
        });
        assert_eq!(other.with(|editor| editor.value().selection.anchor), anchor);
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Home,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::new(anchor, first_end)
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::End,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            "一二三四五六七八九十".repeat(4).len()
        );
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Home,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            0
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        other.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(0)));
        lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
        assert!(lane.reconciler.editor(owner).unwrap().same_binding(&other));
        assert_eq!(
            lane.surface
                .text_primitive(owner)
                .unwrap()
                .layout
                .as_ref()
                .unwrap()
                .lines
                .len(),
            1
        );
        assert!(!lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Enter
        }));
        other.update(|editor| {
            editor.set_text("helloאבגד");
            editor.set_selection(ui_core::TextSelection::collapsed(11));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
        let revision = other.with(|editor| editor.revision());
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        let target = other.with(|editor| editor.value().selection.caret);
        assert_eq!(target.offset, 9, "plain Right follows visual Hebrew order");
        assert!(other.with(|editor| editor.revision()) > revision);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left,
        });
        let selected = other.with(|editor| editor.value().selection);
        assert_eq!(selected.anchor, target);
        assert_eq!(selected.caret.offset, 11);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(target)
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            5,
            "Ctrl+Right follows visual word order inside a Hebrew run"
        );
        other.update(|editor| {
            editor.set_text("abc אבגד");
            editor.set_selection(ui_core::TextSelection::collapsed(
                ui_core::TextPosition::new(10, ui_core::TextAffinity::Upstream),
            ));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        }));
        let anchor = other.with(|editor| editor.value().selection.anchor);
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::new(anchor, ui_core::TextPosition::from(4))
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(anchor)
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        lane.handle(&ui_core::Event::Preedit(Some(Preedit::new("pending", 7))));
        let held = other.with(|editor| editor.value().selection);
        assert!(lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left
        }));
        assert_eq!(
            lane.router.command_result(),
            ui_core::CommandResult::Handled
        );
        assert_eq!(other.with(|editor| editor.value().selection), held);
        lane.handle(&ui_core::Event::Preedit(None));
        other.update(|editor| editor.set_selection(ui_core::TextSelection::new(0, 13)));
        lane.handle(&ui_core::Event::Text("אב".into()));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            2,
            "a key in the same burst uses committed text, not the previous frame"
        );
        other.update(|editor| {
            editor.set_text("");
            editor.set_selection(ui_core::TextSelection::collapsed(0));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, |_cx| {
            View::text_input()
                .node_id(Id::str("other-editor"))
                .placeholder("Placeholder must not provide editable stops")
                .width(180.0)
                .height(40.0)
                .into()
        });
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(0)
        );
        other.update(|editor| {
            editor.set_text("一二三四五六七八九十".repeat(4));
            editor.set_selection(ui_core::TextSelection::collapsed(0));
        });
        lane.build((240, 80), 1.0, 0.596, 0.0, None, multiline);
        let first_end = lane
            .surface
            .text_primitive(owner)
            .unwrap()
            .layout
            .as_ref()
            .unwrap()
            .lines[0]
            .range()
            .end;
        let upstream = ui_core::TextPosition::new(first_end, ui_core::TextAffinity::Upstream);
        let downstream = ui_core::TextPosition::from(first_end);
        other.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(upstream)));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(downstream)
        );
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(upstream)
        );
        other.update(|editor| {
            editor.set_selection(ui_core::TextSelection::new(upstream, first_end + 3))
        });
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::collapsed(upstream)
        );
        other.update(|editor| editor.set_text("abcdef"));
        lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
        let start = {
            let text = lane.surface.text_primitive(owner).unwrap();
            lane.surface
                .text()
                .borrow_mut()
                .caret_rect(text, 1, 1.0)
                .unwrap()
                .center()
        };
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(lane.router.captured(), Some(owner));
        for synchronization in [
            ui_core::Event::Ime(Default::default()),
            ui_core::Event::Preedit(None),
            ui_core::Event::DeleteSurrounding {
                before: 0,
                after: 0,
            },
        ] {
            lane.handle(&synchronization);
            assert_eq!(
                lane.router.captured(),
                Some(owner),
                "an unchanged IME synchronization must not cancel selection: {synchronization:?}"
            );
            lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
            assert_eq!(lane.router.captured(), Some(owner));
        }
        lane.handle(&ui_core::Event::PointerMoved {
            pos: Point::new(220.0, start.y),
        });
        assert_eq!(other.with(|editor| editor.value().selection.range()), 1..6);
        lane.handle(&ui_core::Event::Ime(ui_core::input::ime::ImeUpdate {
            delete: Some(Default::default()),
            ..Default::default()
        }));
        assert_eq!(lane.router.captured(), Some(owner));
        assert_eq!(other.with(|editor| editor.value().selection.range()), 1..6);
        assert!(
            !lane.router.dragging(),
            "selection is not an application drag"
        );
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(-20.0, start.y),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(
            other.with(|editor| editor.value().selection),
            ui_core::TextSelection::new(1, 0)
        );
        assert_eq!(lane.router.captured(), None);
        let revision = other.with(|editor| editor.revision());
        lane.handle(&ui_core::Event::PointerMoved { pos: start });
        assert_eq!(other.with(|editor| editor.revision()), revision);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            shift: true,
            ..Default::default()
        }));
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        lane.handle(&ui_core::Event::PointerLeft);
        assert_eq!(lane.router.captured(), Some(owner));
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(220.0, start.y),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(other.with(|editor| editor.value().selection.range()), 1..6);
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(lane.router.captured(), Some(owner));
        lane.handle(&ui_core::Event::Ime(ui_core::input::ime::ImeUpdate {
            preedit: Some(Preedit::new("pending", 7)),
            ..Default::default()
        }));
        assert_eq!(lane.router.captured(), None);
        lane.handle(&ui_core::Event::Preedit(None));
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Right,
        });
        assert_eq!(lane.router.captured(), None);
        let selection = other.with(|editor| editor.value().selection);
        lane.handle(&ui_core::Event::PointerMoved {
            pos: Point::new(220.0, start.y),
        });
        assert_eq!(other.with(|editor| editor.value().selection), selection);
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        lane.set_blocked(true);
        assert_eq!(lane.router.captured(), None);
        lane.set_blocked(false);
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        other.update(|editor| {
            editor.set_text("replacement");
            editor.set_selection(ui_core::TextSelection::collapsed(0));
        });
        lane.handle(&ui_core::Event::PointerMoved {
            pos: Point::new(220.0, start.y),
        });
        assert_eq!(lane.router.captured(), None);
        assert_eq!(
            other.with(|editor| editor.value().selection.caret.offset),
            0
        );
        lane.build((240, 80), 1.0, 0.596, 0.0, None, field(180.0));
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.596, 0.0, None, |_cx| {
            View::text_input()
                .node_id(Id::str("other-editor"))
                .width(180.0)
                .height(40.0)
                .padding(8.0)
                .editor(model.clone())
                .into()
        });
        assert_eq!(lane.router.captured(), None);
        let rebound = lane.reconciler.editor(owner).unwrap();
        assert!(!rebound.same_binding(&other));
        let other = rebound;
        other.update(|editor| editor.set_text("另一个"));
        lane.handle(&ui_core::Event::Preedit(Some(Preedit::new("pending", 7))));
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        assert!(lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Char('x'),
        }));
        assert_eq!(
            lane.router.command_result(),
            ui_core::CommandResult::Handled
        );
        assert!(lane.take_copies().is_empty());
        assert_eq!(other.with(|editor| editor.value().text.clone()), "另一个");
        lane.handle(&ui_core::Event::PointerPressed {
            pos: start,
            button: ui_core::PointerButton::Primary,
        });
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 0.6, 0.1, None, |_| View::empty());
        assert_eq!(lane.router.captured(), None);
        assert!(!lane.ime_state().enabled);
        assert!(!lane.handle(&ui_core::Event::Text("误".into())));

        lane.routing_changed = false;
        let blinking = |cx: &mut ui_core::Cx<'_>| {
            cx.request_focus(Id::str("blink-editor"));
            View::text_input()
                .node_id(Id::str("blink-editor"))
                .text_value("abcdef")
                .width(180.0)
                .height(40.0)
                .into()
        };
        lane.build((240, 80), 1.0, 1.0, 0.0, None, blinking);
        let blink_owner = lane.router.focused().unwrap();
        assert_eq!(
            lane.next_wake(),
            Some(std::time::Duration::from_millis(500))
        );
        let mut runtime = crate::retained_runtime::RetainedRuntime::new(
            lane,
            crate::frame_clock::FrameClock::scripted(vec![1.2]),
            1.0,
            0,
        );
        let wake = runtime.next_wake().unwrap().as_secs_f64();
        assert!(
            (wake - 0.3).abs() < 1e-6,
            "live time must not postpone the blink deadline: {wake}"
        );
        let mut lane = std::mem::replace(
            runtime.frame_mut(),
            super::TemplateFrame::new(
                crate::surface::SurfaceHost::new(),
                Rc::new(RefCell::new(ui_core::SignalStore::new())),
            ),
        );
        lane.build((240, 80), 1.0, 1.5, 0.5, None, blinking);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_none()
        );
        assert!(lane.ime_state().enabled && lane.ime_state().cursor.is_some());
        assert!(
            !lane.is_animating(),
            "blink is a deadline, not continuous animation"
        );
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers::default()));
        lane.handle(&ui_core::Event::KeyPressed {
            key: ui_core::Key::Left,
        });
        lane.build((240, 80), 1.0, 1.6, 0.1, None, blinking);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_none()
        );
        lane.handle(&ui_core::Event::Text("x".into()));
        lane.build((240, 80), 1.0, 1.7, 0.1, None, blinking);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_some()
        );
        assert_eq!(
            lane.next_wake(),
            Some(std::time::Duration::from_millis(500))
        );
        lane.set_blocked(true);
        assert_eq!(lane.next_wake(), None);
        lane.build((240, 80), 1.0, 1.8, 0.1, None, blinking);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_none()
        );
        lane.set_blocked(false);
        lane.build((240, 80), 1.0, 1.9, 0.1, None, blinking);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_some()
        );

        let blink_editor = lane.reconciler.editor(blink_owner).unwrap();
        blink_editor.update(|editor| editor.set_selection(ui_core::TextSelection::new(0, 2)));
        lane.build((240, 80), 1.0, 2.0, 0.1, None, blinking);
        assert_eq!(lane.next_wake(), None);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .selection
                .is_some()
        );
        blink_editor.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(2)));
        lane.handle(&ui_core::Event::Preedit(Some(Preedit::new("ni", 2))));
        lane.build((240, 80), 1.0, 2.1, 0.1, None, blinking);
        assert_eq!(lane.next_wake(), None);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_some()
        );
        lane.handle(&ui_core::Event::Preedit(None));
        lane.build((240, 80), 1.0, 2.2, 0.1, None, blinking);
        assert_eq!(
            lane.next_wake(),
            Some(std::time::Duration::from_millis(500))
        );
        let mut props = ui_core::Props::new();
        props.set(ui_core::view::MotionPreference::Reduced);
        lane.style_env = Some(ui_core::Env::with_props(lane.style_env.clone(), (), props));
        lane.build((240, 80), 1.0, 2.8, 0.6, None, blinking);
        assert_eq!(lane.next_wake(), None);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_some()
        );

        lane.style_env = None;
        let saved = blink_editor.with(|editor| editor.value().clone());
        lane.handle(&ui_core::Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(lane.router.captured(), Some(blink_owner));
        let selection = blink_editor.with(|editor| editor.value().selection);
        lane.handle(&ui_core::Event::Focused(false));
        assert_eq!(lane.router.captured(), None);
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(200.0, 10.0),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(
            blink_editor.with(|editor| editor.value().selection),
            selection
        );
        lane.handle(&ui_core::Event::Focused(true));
        lane.build((240, 80), 1.0, 2.805, 0.005, None, blinking);
        lane.handle(&ui_core::Event::Preedit(Some(Preedit::new("pending", 7))));
        lane.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
            ctrl: true,
            ..Default::default()
        }));
        lane.set_blocked(true);
        lane.handle(&ui_core::Event::Focused(false));
        lane.set_blocked(false);
        assert_eq!(lane.router.captured(), None);
        assert_eq!(lane.router.focused(), Some(blink_owner));
        assert_eq!(lane.router.modifiers(), ui_core::Modifiers::NONE);
        assert!(blink_editor.with(|editor| editor.preedit().is_none()));
        let generation = lane.ime_state().reset_generation;
        lane.handle(&ui_core::Event::Focused(false));
        assert_eq!(lane.ime_state().reset_generation, generation);
        let inactive = blink_editor.with(|editor| editor.value().clone());
        assert_eq!(inactive.text, saved.text);
        assert!(!lane.handle(&ui_core::Event::Text("stale".into())));
        assert!(!lane.handle(&ui_core::Event::Ime(Default::default())));
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(200.0, 10.0),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(blink_editor.with(|editor| editor.value().clone()), inactive);
        lane.build((240, 80), 1.0, 2.81, 0.01, None, blinking);
        assert!(!lane.ime_state().enabled);
        assert_eq!(lane.next_wake(), None);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_none()
        );
        let inactive_generation = lane.ime_state().reset_generation;
        lane.handle(&ui_core::Event::Focused(true));
        lane.build((240, 80), 1.0, 2.82, 0.01, None, blinking);
        assert!(lane.ime_state().enabled);
        assert!(lane.ime_state().reset_generation > inactive_generation);
        assert_eq!(blink_editor.with(|editor| editor.value().clone()), inactive);
        assert!(
            lane.surface
                .text_primitive(blink_owner)
                .unwrap()
                .caret
                .is_some()
        );
        blink_editor.update(|editor| editor.set_selection(ui_core::TextSelection::new(0, 2)));
        lane.handle(&ui_core::Event::Focused(false));
        lane.build((240, 80), 1.0, 2.825, 0.005, None, blinking);
        let primitive = lane.surface.text_primitive(blink_owner).unwrap();
        assert!(primitive.selection.is_some());
        assert!(primitive.caret.is_none());
        lane.handle(&ui_core::Event::Focused(true));
        lane.build((240, 80), 1.0, 2.83, 0.005, None, blinking);
        lane.handle(&ui_core::Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: ui_core::PointerButton::Primary,
        });
        let selection = blink_editor.with(|editor| editor.value().selection);
        lane.handle(&ui_core::Event::PointerCancelled);
        assert_eq!(lane.router.captured(), None);
        assert_eq!(lane.router.pressed(), None);
        assert_eq!(lane.router.focused(), Some(blink_owner));
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(200.0, 10.0),
            button: ui_core::PointerButton::Primary,
        });
        assert_eq!(
            blink_editor.with(|editor| editor.value().selection),
            selection
        );

        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 2.9, 0.1, None, |_cx| {
            View::column()
                .sense(ui_core::Sense::DRAG)
                .width(240.0)
                .height(80.0)
                .child(
                    View::text_input()
                        .text_value("abcdef")
                        .width(180.0)
                        .height(40.0),
                )
                .into()
        });
        lane.handle(&ui_core::Event::PointerPressed {
            pos: Point::new(20.0, 20.0),
            button: ui_core::PointerButton::Primary,
        });
        let selected_owner = lane.router.focused().unwrap();
        assert_eq!(lane.router.captured(), Some(selected_owner));
        lane.handle(&ui_core::Event::PointerMoved {
            pos: Point::new(220.0, 20.0),
        });
        assert!(
            !lane.router.dragging(),
            "the parent must not steal editor selection"
        );
        assert_eq!(lane.routing().drag_owner, None);
        lane.handle(&ui_core::Event::PointerReleased {
            pos: Point::new(220.0, 20.0),
            button: ui_core::PointerButton::Primary,
        });

        for (multiline, scale, granular) in [
            (false, 1.0, false),
            (true, 1.5, false),
            (false, 1.0, true),
            (true, 1.5, true),
        ] {
            let mut selecting = self::lane(
                ".clip { width: 160px; height: 70px; overflow: hidden; \
                 transform: translate(12px, 8px) scale(1.1); transform-origin: top left; } \
                 .edit { width: 220px; height: 100px; padding: 8px; flex-shrink: 0; }",
            );
            let text = "abcdefghij ".repeat(120);
            let field = |_cx: &mut ui_core::Cx<'_>| {
                View::column()
                    .child(
                        View::column().class("clip").child(
                            View::text_input()
                                .class("edit")
                                .multiline(multiline)
                                .text_value(&text),
                        ),
                    )
                    .into()
            };
            selecting.build((480, 240), scale, 10.0, 0.0, None, field);
            let owner = selecting
                .reconciler
                .nodes()
                .find(|node| selecting.reconciler.editor(node.id).is_some())
                .unwrap()
                .id;
            let editor = selecting.reconciler.editor(owner).unwrap();
            let parent = selecting.reconciler.node(owner).unwrap().parent.unwrap();
            let parent_bounds = selecting.reconciler.node(parent).unwrap().visual_rect();
            let parent_route = selecting.reconciler.node(parent).unwrap().route;
            let primitive = selecting.surface.text_primitive(owner).unwrap();
            let transform = primitive.zoom.unwrap();
            let start = transform.apply_point(
                selecting
                    .surface
                    .text()
                    .borrow_mut()
                    .caret_rect(primitive, if granular { 0 } else { 1 }, scale)
                    .unwrap()
                    .center(),
            );
            let clip =
                ui_core::render::transform::template_bounds(&selecting.reconciler, owner).unwrap();
            let outside = if multiline {
                Point::new(start.x, clip.max_y() + 30.0)
            } else {
                Point::new(clip.max_x() + 30.0, start.y)
            };
            let (mut expected, hidden) = {
                let primitive = selecting.surface.text_primitive(owner).unwrap();
                let clip = selecting.surface.text_clip(owner).unwrap();
                let inverse = transform.inverse().unwrap();
                let visible = inverse.apply_point(Point::new(
                    outside.x.clamp(clip.min_x(), clip.max_x()),
                    outside.y.clamp(clip.min_y(), clip.max_y()),
                ));
                let mut pass = selecting.surface.text().borrow_mut();
                (
                    pass.position_at(primitive, visible, scale),
                    pass.position_at(primitive, inverse.apply_point(outside), scale),
                )
            };
            assert_ne!(
                expected, hidden,
                "ancestor clipping must change the hit position"
            );
            let anchor = if granular {
                expected = super::SelectionBase::unit(
                    &text,
                    expected,
                    super::SelectionGranularity::Word,
                    multiline,
                )
                .caret;
                ui_core::TextPosition::from(0)
            } else {
                ui_core::TextPosition::new(1, ui_core::TextAffinity::Upstream)
            };
            editor.update(|editor| editor.set_selection(ui_core::TextSelection::collapsed(anchor)));
            selecting.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
                shift: !granular,
                ..Default::default()
            }));
            if granular {
                selecting.handle_at(
                    &ui_core::Event::PointerPressed {
                        pos: start,
                        button: ui_core::PointerButton::Primary,
                    },
                    9.9,
                );
                selecting.handle_at(
                    &ui_core::Event::PointerReleased {
                        pos: start,
                        button: ui_core::PointerButton::Primary,
                    },
                    9.91,
                );
            }
            selecting.handle_at(
                &ui_core::Event::PointerPressed {
                    pos: start,
                    button: ui_core::PointerButton::Primary,
                },
                10.0,
            );
            selecting.handle_at(&ui_core::Event::PointerMoved { pos: outside }, 10.0);
            selecting.build((480, 240), scale, 10.0, 0.0, None, field);
            let before = selecting.editor_offsets[&owner].offset();
            let selection = editor.with(|editor| editor.value().selection);
            assert_eq!(selection.anchor, anchor);
            assert_eq!(
                selection.position(),
                expected,
                "captured endpoint must hit the visible viewport"
            );
            selecting.build((480, 240), scale, 10.1, 0.1, None, field);
            let after = selecting.editor_offsets[&owner].offset();
            let active = editor.with(|editor| editor.value().selection);
            assert!(
                if multiline {
                    after.y > before.y
                } else {
                    after.x > before.x
                },
                "stationary captured pointer must scroll: {before:?} -> {after:?}"
            );
            assert!(if granular {
                active.caret.offset >= selection.caret.offset
            } else {
                active.caret.offset > selection.caret.offset
            });
            assert_eq!(active.anchor, selection.anchor);
            if granular {
                assert_eq!(
                    ui_core::text::text_input::word_at(
                        &text,
                        active.caret.offset.saturating_sub(1)
                    )
                    .end,
                    active.caret.offset,
                    "stationary autoscroll must keep whole words"
                );
            }
            assert_eq!(
                selecting.reconciler.node(parent).unwrap().visual_rect(),
                parent_bounds
            );
            assert_eq!(selecting.next_wake(), Some(std::time::Duration::ZERO));
            assert!(selecting.scrolls.get(&parent_route).is_none_or(
                |state| state.offset == ui_core::input::scroll::ScrollOffset::default()
            ));
            let primitive = selecting.surface.text_primitive(owner).unwrap();
            assert_eq!(primitive.selection.as_ref().unwrap().range, active.range());
            let painted = selecting
                .surface
                .text()
                .borrow_mut()
                .caret_rect(primitive, active.position(), scale)
                .unwrap();
            assert_eq!(
                selecting.ime_state().cursor,
                Some(transform.apply_rect(painted))
            );
            selecting.build((480, 240), scale, 10.1, 0.0, None, field);
            assert_eq!(selecting.editor_offsets[&owner].offset(), after);
            selecting.handle_at(&ui_core::Event::PointerMoved { pos: start }, 10.1);
            assert_eq!(selecting.next_wake(), None);
            selecting.build((480, 240), scale, 20.0, 9.9, None, field);
            assert_eq!(selecting.editor_offsets[&owner].offset(), after);
            selecting.handle_at(&ui_core::Event::PointerMoved { pos: outside }, 20.0);
            selecting.build((480, 240), scale, 20.1, 0.1, None, field);
            let resumed = selecting.editor_offsets[&owner].offset();
            let distance = if multiline {
                resumed.y - after.y
            } else {
                resumed.x - after.x
            };
            assert!(distance > 0.0 && distance <= 40.01, "{distance}");
            if granular {
                let endpoint = editor.with(|editor| editor.value().selection.caret.offset);
                assert!(endpoint > selection.caret.offset);
                assert_eq!(
                    ui_core::text::text_input::word_at(&text, endpoint.saturating_sub(1)).end,
                    endpoint
                );
            }
            selecting.build((480, 240), scale, 200.0, 179.9, None, field);
            let exhausted = selecting.editor_offsets[&owner].offset();
            assert_eq!(selecting.next_wake(), None);
            assert_eq!(selecting.router.captured(), Some(owner));
            selecting.build((480, 240), scale, 201.0, 1.0, None, field);
            assert_eq!(selecting.editor_offsets[&owner].offset(), exhausted);
            let reverse = Point::new(clip.min_x() - 30.0, clip.min_y() - 30.0);
            selecting.handle_at(&ui_core::Event::PointerMoved { pos: reverse }, 201.0);
            selecting.build((480, 240), scale, 201.1, 0.1, None, field);
            let reversed = selecting.editor_offsets[&owner].offset();
            assert!(if multiline {
                reversed.y < exhausted.y
            } else {
                reversed.x < exhausted.x
            });
            selecting.handle_at(&ui_core::Event::PointerCancelled, 201.1);
            assert!(!selecting.is_animating());
            assert_eq!(selecting.router.captured(), None);
            for value in ["", "abc"] {
                editor.update(|editor| editor.set_text(value));
                selecting.build((480, 240), scale, 202.0, 0.9, None, field);
                selecting.handle_at(
                    &ui_core::Event::PointerPressed {
                        pos: start,
                        button: ui_core::PointerButton::Primary,
                    },
                    202.0,
                );
                selecting.handle_at(&ui_core::Event::PointerMoved { pos: outside }, 202.0);
                selecting.build((480, 240), scale, 202.1, 0.1, None, field);
                assert_eq!(
                    selecting.next_wake(),
                    None,
                    "fitting text has no scroll activity"
                );
                selecting.handle_at(&ui_core::Event::PointerCancelled, 202.1);
            }
        }

        let mut scrolling = self::lane("");
        let value = "one two three four five six seven eight nine ten\n".repeat(40);
        let field = |_cx: &mut ui_core::Cx<'_>| {
            View::text_input()
                .multiline(true)
                .text_value(&value)
                .width(160.0)
                .height(60.0)
                .into()
        };
        scrolling.build((240, 160), 1.0, 0.0, 0.0, None, field);
        scrolling.handle_at(
            &ui_core::Event::PointerPressed {
                pos: Point::new(20.0, 20.0),
                button: ui_core::PointerButton::Primary,
            },
            0.0,
        );
        scrolling.handle_at(
            &ui_core::Event::PointerReleased {
                pos: Point::new(20.0, 20.0),
                button: ui_core::PointerButton::Primary,
            },
            0.0,
        );
        scrolling.build((240, 160), 1.0, 0.0, 0.0, None, field);
        let owner = scrolling.router.focused().unwrap();
        let editor = scrolling.reconciler.editor(owner).unwrap();
        let selection = editor.with(|editor| editor.value().selection);
        scrolling
            .editor_offsets
            .get_mut(&owner)
            .unwrap()
            .jump(Point::new(-1.0, 120.0));
        scrolling.build((240, 160), 1.0, 0.1, 0.1, None, field);
        assert_eq!(
            scrolling.editor_offsets[&owner].offset().y,
            120.0,
            "an idle focused caret must not undo manual scrolling"
        );
        assert_eq!(editor.with(|editor| editor.value().selection), selection);
        scrolling.handle_at(&ui_core::Event::Text("x".into()), 0.1);
        scrolling.build((240, 160), 1.0, 0.2, 0.1, None, field);
        assert!(scrolling.editor_offsets[&owner].offset().y < 60.0);

        for boundary in ["auto", "contain", "none"] {
            let mut nested = self::lane(&format!(
                ".outer {{ width: 220px; height: 140px; overflow: auto; }} \
                 .edit {{ width: 160px; height: 60px; flex-shrink: 0; \
                 overscroll-behavior: {boundary}; }} \
                 .filler {{ height: 900px; width: 100px; flex-shrink: 0; }}"
            ));
            let field = |_cx: &mut ui_core::Cx<'_>| {
                View::column()
                    .class("outer")
                    .node_id(Id::str("wheel-parent"))
                    .child(
                        View::text_input()
                            .class("edit")
                            .multiline(true)
                            .text_value(&value),
                    )
                    .child(View::column().class("filler"))
                    .into()
            };
            nested.build((300, 200), 1.0, 0.0, 0.0, None, field);
            let owner = nested
                .reconciler
                .nodes()
                .find(|node| nested.reconciler.editor(node.id).is_some())
                .unwrap()
                .id;
            let editor = nested.reconciler.editor(owner).unwrap();
            let parent = Id::str("wheel-parent");
            let wheel = |pos, amount, precision| ui_core::Event::Scroll {
                pos,
                delta: Point::new(0.0, amount),
                input: ui_core::input::scroll::ScrollInput {
                    precision,
                    ..Default::default()
                },
            };
            let precise = ui_core::input::scroll::ScrollPrecision::Precise;
            assert!(nested.handle_at(&wheel(Point::new(20.0, 20.0), 40.0, precise), 0.0));
            nested.build((300, 200), 1.0, 0.1, 0.1, None, field);
            assert_eq!(nested.router.focused(), None);
            assert_eq!(
                nested.editor_offsets[&owner].offset().y,
                40.0,
                "an unfocused hovered editor must scroll first"
            );
            assert!(
                nested
                    .scrolls
                    .get(&parent)
                    .is_none_or(|state| state.offset.y == 0.0)
            );
            nested.handle_at(
                &ui_core::Event::PointerPressed {
                    pos: Point::new(20.0, 20.0),
                    button: ui_core::PointerButton::Primary,
                },
                0.1,
            );
            nested.handle_at(
                &ui_core::Event::PointerReleased {
                    pos: Point::new(20.0, 20.0),
                    button: ui_core::PointerButton::Primary,
                },
                0.1,
            );
            nested.build((300, 200), 1.0, 0.1, 0.0, None, field);
            let selection = editor.with(|editor| editor.value().selection);
            let offset = nested.editor_offsets[&owner].offset();
            assert!(nested.handle_at(&wheel(Point::new(190.0, 100.0), 20.0, precise), 0.1));
            nested.build((300, 200), 1.0, 0.2, 0.1, None, field);
            nested.build((300, 200), 1.0, 0.3, 0.1, None, field);
            assert_eq!(
                nested.scrolls[&parent].offset.y, 20.0,
                "focus outside the wheel hit chain must not reveal or consume"
            );
            assert_eq!(nested.editor_offsets[&owner].offset(), offset);
            assert_eq!(editor.with(|editor| editor.value().selection), selection);
            let viewport = nested.editor_offsets.get_mut(&owner).unwrap();
            viewport.jump(Point::new(viewport.minimum.x, viewport.maximum.y - 10.0));
            nested.handle_at(&wheel(Point::new(20.0, 20.0), 40.0, precise), 0.3);
            nested.build((300, 200), 1.0, 0.4, 0.1, None, field);
            assert_eq!(
                nested.editor_offsets[&owner].offset().y,
                nested.editor_offsets[&owner].maximum.y
            );
            assert_eq!(
                nested.scrolls[&parent].offset.y,
                if boundary == "auto" { 50.0 } else { 20.0 },
                "only the unconsumed distance may reach an ancestor"
            );
            assert_eq!(editor.with(|editor| editor.value().selection), selection);
            if boundary == "auto" {
                assert!(nested.handle_at(
                    &wheel(
                        Point::new(20.0, 5.0),
                        -40.0,
                        ui_core::input::scroll::ScrollPrecision::Discrete
                    ),
                    0.4
                ));
                assert!(nested.editor_offsets[&owner].motion.is_animating());
                let before = nested.editor_offsets[&owner].offset();
                nested.build((300, 200), 1.0, 0.5, 0.1, None, field);
                let after = nested.editor_offsets[&owner].offset();
                assert!(after.y < before.y && after.y > before.y - 40.0);
                nested.build((300, 200), 1.0, 0.8, 0.3, None, field);
                assert_eq!(nested.editor_offsets[&owner].offset().y, before.y - 40.0);
                assert!(!nested.editor_offsets[&owner].motion.is_animating());
            }
            nested
                .scrolls
                .get_mut(&parent)
                .unwrap()
                .jump(Default::default());
            nested.build((300, 200), 1.0, 0.8, 0.0, None, field);
            let bar = nested
                .editor_scrollbars(owner)
                .into_iter()
                .find(|bar| bar.axis == crate::scroll::ScrollAxis::Vertical)
                .unwrap();
            let primitive = nested.surface.text_primitive(owner).unwrap();
            let transform = primitive
                .zoom
                .unwrap_or(ui_core::render::draw::Transform::IDENTITY);
            let start = transform.apply_point(bar.thumb.center());
            nested.handle_at(
                &ui_core::Event::PointerPressed {
                    pos: start,
                    button: ui_core::PointerButton::Primary,
                },
                0.8,
            );
            assert!(nested.editor_scrollbar.is_some());
            assert_eq!(
                nested.router.captured(),
                None,
                "scrollbar dragging must not start text selection"
            );
            let top =
                transform.apply_point(Point::new(bar.track.center().x, bar.track.min_y() - 30.0));
            nested.handle_at(&ui_core::Event::PointerMoved { pos: top }, 0.8);
            nested.build((300, 200), 1.0, 0.9, 0.1, None, field);
            assert_eq!(nested.editor_offsets[&owner].offset().y, 0.0);
            assert_eq!(editor.with(|editor| editor.value().selection), selection);
            assert_eq!(nested.router.focused(), Some(owner));
            assert!(!nested.editor_offsets[&owner].motion.is_animating());
            assert!(
                nested.surface.resolved().owners.rects.contains(&owner),
                "the scrollbar belongs to the editor's paint order"
            );
            nested.handle_at(
                &ui_core::Event::PointerReleased {
                    pos: top,
                    button: ui_core::PointerButton::Primary,
                },
                0.9,
            );
            assert!(nested.editor_scrollbar.is_none());
            nested.build((300, 200), 1.0, 1.0, 0.1, None, field);
            assert_eq!(nested.editor_offsets[&owner].offset().y, 0.0);
        }

        let mut fitting = self::lane("");
        let block = ui_core::TextBlock::plain("abcdefghij", ui_core::TextStyle::default());
        let width = fitting
            .surface
            .text()
            .borrow_mut()
            .layout(&block, f32::INFINITY)
            .width
            + 1.0;
        fitting.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            View::text_input()
                .multiline(true)
                .text_value("abcdefghij\nabcdefghij\nabcdefghij\nabcdefghij")
                .width(width)
                .height(30.0)
                .into()
        });
        let owner = fitting.reconciler.root().unwrap();
        let bars = fitting.editor_scrollbars(owner);
        assert!(
            bars.iter()
                .any(|bar| bar.axis == crate::scroll::ScrollAxis::Vertical)
        );
        assert!(
            !bars
                .iter()
                .any(|bar| bar.axis == crate::scroll::ScrollAxis::Horizontal),
            "caret allowance is not horizontal content overflow: width={width}, range={:?}",
            fitting.editor_offsets[&owner].maximum
        );

        let reads = Rc::new(RefCell::new(Vec::new()));
        lane.routing_changed = false;
        lane.build((240, 80), 1.0, 3.0, 0.1, None, |_| {
            let reads = Rc::clone(&reads);
            View::column()
                .width(100.0)
                .height(50.0)
                .on(ui_core::input::handlers::EventKind::Click, move |event| {
                    reads.borrow_mut().push(event.read_clipboard_text());
                    reads.borrow_mut().push(event.read_clipboard_text());
                })
                .into()
        });
        let click = Point::new(20.0, 20.0);
        lane.handle(&ui_core::Event::PointerPressed {
            pos: click,
            button: ui_core::PointerButton::Primary,
        });
        lane.handle(&ui_core::Event::PointerReleased {
            pos: click,
            button: ui_core::PointerButton::Primary,
        });
        let commands = lane.take_copies();
        let requests: Vec<_> = commands
            .into_iter()
            .map(|command| match command {
                crate::clipboard::ClipboardCommand::ReadText { request } => request,
                command => panic!("unexpected command {command:?}"),
            })
            .collect();
        assert_eq!(requests.len(), 2);
        assert_ne!(requests[0], requests[1]);
        assert!(reads.borrow_mut()[0].try_take_result().is_none());
        lane.set_blocked(true);
        lane.handle(&ui_core::Event::Focused(false));
        assert!(lane.handle(&ui_core::Event::ClipboardRead {
            request: requests[1],
            result: Ok(Some("raw text".into())),
        }));
        assert_eq!(
            reads.borrow_mut()[1].try_take_result(),
            Some(Ok(Some("raw text".into())))
        );
        assert_eq!(other.with(|editor| editor.value().text.clone()), "另一个");
        assert!(!lane.handle(&ui_core::Event::ClipboardRead {
            request: requests[1],
            result: Ok(Some("duplicate".into())),
        }));
        drop(lane);
        assert_eq!(
            reads.borrow_mut()[0].try_take_result(),
            Some(Err(crate::clipboard::ClipboardReadError::RuntimeClosed))
        );
    }

    #[test]
    fn inherited_targets_and_display_samples_stay_separate_across_style_changes() {
        use ui_core::render::draw::{DrawList, paint_reconciler_into};

        let mut lane = lane(
            ".outer { color: red; font-size: 10px; background-color: red; padding: 10px; text-decoration: underline; \
                 transition: color 2s linear, font-size 2s linear, background-color 2s linear, padding 2s linear; } \
             .outer.changed { color: lime; font-size: 20px; background-color: lime; padding: 20px; } \
             .inner { color: blue; font-size: 30px; background-color: blue; padding: 30px; text-decoration: underline double; \
                 transition: color 1s linear, font-size 1s linear, background-color 1s linear, padding 1s linear; } \
             .changed .inner { color: unset; font-size: inherit; background-color: inherit; padding: inherit; } \
             .changed .inner.local { color: lime; font-size: 20px; background-color: lime; padding: 20px; transition: none; }",
        );
        for (changed, local, now, size, color, padding) in [
            (
                false,
                false,
                0.0,
                30.0,
                ui_core::Color::rgb(0.0, 0.0, 1.0),
                30.0,
            ),
            (
                true,
                false,
                0.0,
                30.0,
                ui_core::Color::rgb(0.0, 0.0, 1.0),
                30.0,
            ),
            (
                true,
                false,
                0.5,
                25.0,
                ui_core::Color::rgb(0.0, 0.5, 0.5),
                25.0,
            ),
            (
                true,
                false,
                1.0,
                15.0,
                ui_core::Color::rgb(0.5, 0.5, 0.0),
                15.0,
            ),
            (
                true,
                true,
                1.0,
                20.0,
                ui_core::Color::rgb(0.0, 1.0, 0.0),
                20.0,
            ),
            (
                true,
                false,
                1.0,
                15.0,
                ui_core::Color::rgb(0.5, 0.5, 0.0),
                15.0,
            ),
            (
                true,
                false,
                1.5,
                17.5,
                ui_core::Color::rgb(0.25, 0.75, 0.0),
                17.5,
            ),
        ] {
            lane.input_pending = true;
            lane.build((300, 200), 1.0, now, 0.0, None, |_| {
                let mut root = View::column().class("outer");
                if changed {
                    root = root.class("changed");
                }
                let mut inner = View::text("child").class("inner");
                if local {
                    inner = inner.class("local");
                }
                View::from(root.child(inner))
            });
            let root = lane.reconciler.root().expect("root");
            let child = lane.reconciler.node(root).expect("root").children[0];
            let viewport = ui_core::Rect::new(0.0, 0.0, 300.0, 200.0);
            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &lane.reconciler, viewport);
            assert_eq!(list.prims.texts[0].block.runs[0].style.size, size);
            assert_eq!(
                list.prims.texts[0].block.base_style.as_ref().unwrap().size,
                size,
                "the anonymous inline uses displayed metrics, not the target"
            );
            assert_eq!(list.prims.texts[0].ink, color);
            let decorations = &list.prims.texts[0].decorations;
            assert_eq!(decorations.len(), 2);
            assert!(list.prims.texts[0].block.decorations.is_empty());
            assert_eq!(
                decorations[0].font.size,
                10.0 + if changed { now as f32 * 5.0 } else { 0.0 }
            );
            assert_eq!(decorations[1].font.size, size);
            assert_eq!(decorations[1].color, color);
            let child_rect = lane.reconciler.node(child).expect("child").visual_rect();
            assert_eq!(
                list.prims.texts[0].origin.x - child_rect.origin.x,
                padding,
                "now={now} local={local}"
            );
        }
    }

    #[test]
    fn retirement_finishes_before_resource_publication_and_host_commands() {
        use ui_core::render::draw::{Canvas, CanvasId, DrawList};
        use ui_core::view::Component;

        #[derive(PartialEq)]
        struct Body(ui_core::Signal<u32>);

        impl ui_core::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, cx: &mut ui_core::Cx<'_>) -> impl Into<View> {
                cx.canvas(Canvas {
                    id: CanvasId(1),
                    size: (1, 1),
                    version: 1,
                    list: DrawList::default(),
                });
                View::empty()
            }

            fn on_unmount(&self, cx: &mut ui_core::Cx<'_>) {
                self.0.set(self.0.peek() + 1);
                cx.copy_text("unmounted");
                cx.nudge_pointer(2.0, 3.0);
                cx.close_window();
                cx.canvas(Canvas {
                    id: CanvasId(2),
                    size: (1, 1),
                    version: 1,
                    list: DrawList::default(),
                });
            }
        }

        let mut lane = lane("");
        let count = ui_core::Signal::new(lane.signals(), ui_core::Id::str("unmounts"), || 0);
        let visible = ui_core::Signal::new(lane.signals(), ui_core::Id::str("visible"), || true);
        let build = || {
            let value = count.get();
            let mut root = View::column().height(value as f32);
            if visible.get() {
                root = root.child(Body(count.clone()));
            }
            View::from(root)
        };
        lane.build((100, 100), 1.0, 0.0, 0.0, None, |_| build());
        assert_eq!(lane.canvases.len(), 1);
        visible.set(false);
        lane.build((100, 100), 1.0, 0.0, 0.0, None, |_| build());
        assert_eq!(count.peek(), 1);
        assert!(lane.canvases.is_empty());
        assert!(
            lane.has_pending_update(),
            "the live signal reader still owes a frame"
        );
        lane.build((100, 100), 1.0, 0.0, 0.0, None, |_| build());
        assert_eq!(count.peek(), 1);
        assert_eq!(lane.reconciler.node_count(), 1);
        assert!(!lane.has_pending_update());
        assert_eq!(
            lane.take_copies(),
            [crate::clipboard::ClipboardCommand::Copy {
                content: crate::clipboard::ClipboardContent::Text("unmounted".into()),
                kind: crate::clipboard::ClipboardKind::Selection,
            }]
        );
        assert_eq!(lane.take_nudges(), [(2.0, 3.0)]);
        assert!(lane.take_close());
        assert!(lane.take_copies().is_empty());
        assert!(lane.take_nudges().is_empty());
        assert!(!lane.take_close());
    }

    /// A label takes no input; the pointer still reads its cursor.
    #[test]
    fn a_label_shapes_the_pointer_through_the_lane() {
        let mut lane = lane(".label { cursor: text; }");
        let pointer = Point::new(10.0, 10.0);
        lane.build((200, 100), 1.0, 0.0, 0.0, Some(pointer), |_| {
            View::from(
                View::column()
                    .width(100.0)
                    .height(50.0)
                    .child(View::text("label").class("label").width(80.0).height(20.0)),
            )
        });
        assert_eq!(lane.cursor(), CursorShape::Text);
    }

    /// A control's cursor reaches the pointer even though its label is inert.
    #[test]
    fn a_button_role_shapes_the_pointer_through_the_lane() {
        let mut lane =
            lane("@button { cursor: pointer; } @button:checked .child { cursor: text; }");
        let checked = ui_core::Signal::new(lane.signals(), ui_core::Id::str("checked"), || false);
        lane.build(
            (200, 100),
            1.0,
            0.0,
            0.0,
            Some(Point::new(10.0, 10.0)),
            |_| {
                View::from(
                    View::column()
                        .role(ui_core::view::Role::BUTTON)
                        .checked_signal(checked.clone())
                        .width(100.0)
                        .height(40.0)
                        .child(View::text("press").class("child").width(100.0).height(40.0)),
                )
            },
        );
        assert_eq!(lane.cursor(), CursorShape::PointingHand);
        checked.set(true);
        let damage = lane.build(
            (200, 100),
            1.0,
            0.0,
            0.0,
            Some(Point::new(10.0, 10.0)),
            |_| -> View { panic!("state binding must not rebuild the view") },
        );
        assert!(
            damage.is_none(),
            "cursor-only state changes do not damage pixels"
        );
        assert_eq!(lane.cursor(), CursorShape::Text);
    }

    /// A sheet `font-size` must settle on the paragraph, not stop at the style sink:
    /// the measured line box grows with it.
    #[test]
    fn sheet_font_size_reaches_the_paragraph() {
        let mut lane = lane(".label { font-size: 40px; }");
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column()
                    .fill()
                    .child(View::text("label").class("label")),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let label = lane.reconciler.node(root).expect("root node").children[0];
        let height = lane
            .reconciler
            .node(label)
            .expect("label")
            .visual_rect()
            .size
            .h;
        assert!(
            height >= 30.0,
            "the 40px line box must be taller than the 14px default, got {height}"
        );
    }

    #[test]
    fn builder_text_targets_reach_descendants_and_refresh_without_changing_identity() {
        use crate::style_pass::CssViewExt;
        use ui_core::render::draw::{DrawList, paint_reconciler_into};
        use ui_core::text::Family;
        let mut lane = lane(
            ".root { font-size: 12px; color: black; text-decoration: underline; } \
             .leaf { font-size: inherit; font-family: inherit; width: 2em; height: 2rem; }",
        );
        let family = Family::Named("Origin Test Family");
        let mut retained = None;
        for (declared, inline_css) in [
            (Some(20.0), true),
            (Some(30.0), true),
            (None, true),
            (None, false),
        ] {
            let size = declared.unwrap_or(if inline_css { 8.0 } else { 12.0 });
            let expected_family = if declared.is_some() {
                family
            } else {
                Family::default()
            };
            let color = if declared == Some(20.0) {
                ui_core::Color::WHITE
            } else {
                ui_core::Color::BLACK
            };
            lane.input_pending = true;
            lane.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
                let mut root = View::column().class("root");
                if let Some(size) = declared {
                    root = root.style(
                        ui_core::StyleAttributes::new()
                            .font_size(size)
                            .font_family(family)
                            .color(color),
                    );
                }
                let root = root.child(View::text("inherited").class("leaf"));
                let root = if inline_css {
                    root.style(
                        ui_core::StyleAttributes::new().css(ui_css::InlineStyle::new(vec![
                            ui_css::Declaration::FontSize(8.0.into()),
                        ])),
                    )
                } else {
                    root
                };
                root.into()
            });
            let root = lane.reconciler.root().expect("root");
            let leaf = lane.reconciler.node(root).expect("root").children[0];
            if let Some(previous) = retained {
                assert_eq!(leaf, previous);
            }
            retained = Some(leaf);
            assert_eq!(
                lane.reconciler
                    .node(leaf)
                    .expect("leaf")
                    .visual_rect()
                    .size
                    .w,
                size * 2.0
            );
            assert_eq!(
                lane.reconciler
                    .node(leaf)
                    .expect("leaf")
                    .visual_rect()
                    .size
                    .h,
                size * 2.0
            );
            let viewport = ui_core::Rect::new(0.0, 0.0, 300.0, 200.0);
            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &lane.reconciler, viewport);
            let paragraph = &list.prims.texts[0];
            assert_eq!(paragraph.block.runs[0].style.size, size);
            assert_eq!(paragraph.block.runs[0].style.family, expected_family);
            assert!(paragraph.block.decorations.is_empty());
            assert_eq!(paragraph.decorations[0].font.size, size);
            assert_eq!(paragraph.decorations[0].font.family, expected_family);
            assert_eq!(paragraph.decorations[0].color, color);
        }
    }

    #[test]
    fn root_font_changes_reach_rem_layout_through_a_fixed_font_parent() {
        let mut lane = lane(
            ".root { font-size: 14px; } .root:hover { font-size: 20px; } \
             .fixed { font-size: 12px; } .leaf { width: 2rem; height: 10px; }",
        );
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column().fill().class("root").child(
                    View::column()
                        .width(100.0)
                        .height(30.0)
                        .class("fixed")
                        .child(View::column().class("leaf")),
                ),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let fixed = lane.reconciler.node(root).expect("root node").children[0];
        let leaf = lane.reconciler.node(fixed).expect("fixed parent").children[0];
        assert_eq!(
            lane.reconciler
                .node(leaf)
                .expect("leaf")
                .visual_rect()
                .size
                .w,
            28.0
        );

        for (time, pointer, expected) in [
            (1.0, Point::new(5.0, 5.0), 40.0),
            (2.0, Point::new(150.0, 80.0), 40.0),
            (3.0, Point::new(250.0, 80.0), 28.0),
        ] {
            lane.handle(&ui_core::Event::PointerMoved { pos: pointer });
            lane.build((200, 100), 1.0, time, 0.0, Some(pointer), |_| {
                panic!("a routing-only update must restyle the retained tree")
            });
            assert_eq!(
                lane.reconciler
                    .node(leaf)
                    .expect("retained leaf")
                    .visual_rect()
                    .size
                    .w,
                expected
            );
        }
    }

    #[test]
    fn retained_resize_reconstructs_layer_order_without_declaring_the_view() {
        let mut lane = lane(
            "@media (min-width: 600px) { @layer first {} } \
             @layer second, first; \
             @layer first { .root { width: 40px; height: 10px; } } \
             @layer second { .root { width: 80px; } }",
        );
        lane.build((500, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(View::column().fill().child(View::column().class("root")))
        });
        let root = lane.reconciler.root().expect("root");
        let child = lane.reconciler.node(root).unwrap().children[0];
        assert_eq!(
            lane.reconciler.node(child).unwrap().visual_rect().size.w,
            40.0
        );

        for (width, expected) in [(800, 80.0), (500, 40.0)] {
            let mut cx = ui_core::Cx::new(
                &mut lane.anim,
                lane.surface.frame(),
                width,
                100,
                0.0,
                0.0,
                1.0,
                None,
            );
            cx.attach_style_resolver(
                lane.style_resolver
                    .clone()
                    .map(|resolver| resolver as Rc<dyn ui_core::style::StyleResolver>),
                lane.style_env.clone(),
            );
            assert!(lane.reconciler.restyle(&mut cx));
            lane.engine.solve(
                &mut lane.reconciler,
                root,
                ui_core::Constraints::loose(ui_core::Size::new(width as f32, 100.0)),
            );
            assert_eq!(
                lane.reconciler.node(child).unwrap().visual_rect().size.w,
                expected
            );
        }
    }

    #[test]
    fn box_sizing_preserves_host_bounds_and_defers_content_edge_floors_to_layout() {
        let mut lane = lane(
            ".root { box-sizing: border-box; padding: 10px; border: 2px solid; } \
             .item { width: 100px; height: 10px; padding: 10px; border: 2px solid; flex-shrink: 0; } \
             .border { --sizing: border-box; box-sizing: var(--sizing); width: calc(50% - 20px); } \
             .small { box-sizing: border-box; width: 10px; } \
             .bound { box-sizing: border-box; width: 300px; max-width: 120px; } \
             .absolute { position: absolute; box-sizing: border-box; width: 20px; height: 20px; border: 4px solid; } \
             .holder { width: 80px; height: 40px; margin: 0 0 0 40px; } \
             .nested { left: 30px; top: 20px; }",
        );
        lane.build((500, 400), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column()
                    .fill()
                    .class("root")
                    .child(View::column().class("item"))
                    .child(View::column().class("item").class("border"))
                    .child(View::column().class("item").class("small"))
                    .child(View::column().class("item").class("bound"))
                    .child(View::column().class("absolute"))
                    .child(
                        View::column()
                            .class("holder")
                            .child(View::column().class("absolute").class("nested")),
                    ),
            )
        });
        let root = lane.reconciler.root().unwrap();
        let node = lane.reconciler.node(root).unwrap();
        let widths: Vec<f32> = std::iter::once(root)
            .chain(node.children.iter().copied())
            .map(|child| lane.reconciler.node(child).unwrap().visual_rect().size.w)
            .collect();
        assert_eq!(widths, [500.0, 124.0, 218.0, 24.0, 120.0, 20.0, 80.0]);
        let holder = *node.children.last().unwrap();
        let nested = lane.reconciler.node(holder).unwrap().children[0];
        assert_eq!(
            lane.reconciler.node(nested).unwrap().visual_rect().origin,
            Point::new(30.0, 20.0)
        );
    }

    #[test]
    fn stylesheet_transform_reaches_retained_paint_and_cursor_without_moving_layout() {
        let mut lane = lane(
            ".box { --distance: calc(50% + 1em); width: 100px; height: 40px; \
             font-size: 20px; background-color: red; cursor: pointer; \
             transform: translateX(var(--distance)) scale(2); transform-origin: left top; } \
             .box:hover { transform: translateX(100px) scale(2); transform-origin: center top; \
             transition: transform 1s linear, transform-origin 2s linear; }",
        );
        lane.build((300, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(View::column().fill().child(View::column().class("box")))
        });
        let root = lane.reconciler.root().unwrap();
        let child = lane.reconciler.node(root).unwrap().children[0];
        assert_eq!(
            lane.reconciler.node(child).unwrap().visual_rect().origin.x,
            0.0
        );
        let bounds = ui_core::render::transform::template_bounds(&lane.reconciler, child).unwrap();
        assert_eq!(bounds, ui_core::Rect::new(70.0, 0.0, 200.0, 80.0));
        assert!(lane.consumer_areas().contains(&bounds));
        let pointer = Point::new(120.0, 20.0);
        lane.handle(&ui_core::Event::PointerMoved { pos: pointer });
        lane.build((300, 100), 1.0, 0.0, 0.0, Some(pointer), |_| {
            panic!("hover must not rebuild the declaration")
        });
        assert_eq!(lane.cursor(), CursorShape::PointingHand);
        lane.build((300, 100), 1.0, 0.5, 0.5, Some(pointer), |_| {
            View::from(View::column().fill().child(View::column().class("box")))
        });
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, child)
                .unwrap()
                .origin
                .x,
            72.5
        );
        lane.build((300, 100), 1.0, 1.0, 0.5, Some(pointer), |_| {
            View::from(View::column().fill().child(View::column().class("box")))
        });
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, child)
                .unwrap()
                .origin
                .x,
            75.0
        );
        assert!(lane.is_animating());
        lane.build((300, 100), 1.0, 2.0, 1.0, Some(pointer), |_| {
            View::from(View::column().fill().child(View::column().class("box")))
        });
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, child)
                .unwrap()
                .origin
                .x,
            50.0
        );
        assert!(!lane.is_animating());
    }

    #[test]
    fn popup_geometry_escapes_visual_ancestors_without_changing_logical_ownership() {
        use ui_core::layout::{Fit, Side};
        use ui_core::{ElementRef, Popup, Rect};

        let mut lane = lane(
            ".host { color: #ff0000; transform: translateX(50px) scale(2); \
             transform-origin: left top; opacity: 0.5; overflow: hidden; } \
             .popup { background-color: red; border: 1px solid currentColor; cursor: pointer; } \
             .clipped-anchor { transform: translateY(30px); }",
        );
        let anchor = ElementRef::new();
        let popup = ElementRef::new();
        let nested_anchor = ElementRef::new();
        let nested = ElementRef::new();
        let tail = ElementRef::new();
        let page = |reverse, clipped| {
            let surface = Popup::new(&anchor)
                .key("surface")
                .bind(&popup)
                .class("popup")
                .width(78.0)
                .height(28.0)
                .gap(5.0)
                .fit(Fit::NONE)
                .child(View::column().bind(&nested_anchor).width(10.0).height(10.0))
                .child(
                    Popup::new(&nested_anchor)
                        .bind(&nested)
                        .side(Side::Right)
                        .width(20.0)
                        .height(10.0)
                        .fit(Fit::NONE),
                );
            let mut trigger = View::column()
                .key("anchor")
                .bind(&anchor)
                .width(20.0)
                .height(10.0);
            if clipped {
                trigger = trigger.class("clipped-anchor");
            }
            let host = View::column().class("host").width(40.0).height(20.0);
            let host = if reverse {
                host.child(surface).child(trigger)
            } else {
                host.child(trigger).child(surface)
            };
            View::column()
                .fill()
                .child(host)
                .child(View::column().bind(&tail).height(10.0))
        };
        lane.build((300, 160), 1.0, 0.0, 0.0, None, |_| {
            page(false, false).into()
        });
        let popup_id = lane.reconciler.resolve(&popup).unwrap();
        let host = lane.reconciler.node(popup_id).unwrap().parent.unwrap();
        let root = lane.reconciler.root().unwrap();
        assert_eq!(lane.reconciler.node(host).unwrap().parent, Some(root));
        assert_eq!(
            lane.reconciler
                .node(lane.reconciler.resolve(&tail).unwrap())
                .unwrap()
                .visual_rect()
                .origin
                .y,
            20.0
        );
        let bounds =
            ui_core::render::transform::template_bounds(&lane.reconciler, popup_id).unwrap();
        assert_eq!(bounds, Rect::new(50.0, 25.0, 80.0, 30.0));
        let nested_id = lane.reconciler.resolve(&nested).unwrap();
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, nested_id),
            Some(Rect::new(61.0, 26.0, 20.0, 10.0))
        );
        let point = Point::new(100.0, 45.0);
        assert_eq!(
            ui_core::input::hit::hit_test_template(&lane.reconciler, point),
            Some(popup_id)
        );
        assert_eq!(
            ui_core::render::transform::template_point(&lane.reconciler, popup_id, point),
            Some(Point::new(50.0, 20.0))
        );
        assert_eq!(
            super::cursor_for(
                &lane.reconciler,
                ui_core::input::hit::cursor_hit_test_template(&lane.reconciler, point)
            ),
            CursorShape::PointingHand
        );
        let mut list = ui_core::render::draw::DrawList::new(Rect::new(0.0, 0.0, 300.0, 160.0));
        ui_core::render::draw::paint_reconciler_into(
            &mut list,
            &lane.reconciler,
            Rect::new(0.0, 0.0, 300.0, 160.0),
        );
        let painted = list
            .owners
            .rects
            .iter()
            .position(|owner| *owner == popup_id)
            .unwrap();
        assert_eq!(list.prims.rects[painted].rect, bounds);
        assert!(list.prims.rects[painted].fill.r > 0.9);
        assert!(list.prims.rects[painted].border.unwrap().0.r > 0.9);
        assert_eq!(list.prims.rects[painted].fill.a, 1.0);
        let mut layer_depth = 0;
        for operation in &list.ops {
            use ui_core::render::draw::{Op, PrimKind};
            match operation {
                Op::PushLayer(_) => layer_depth += 1,
                Op::PopLayer => layer_depth -= 1,
                Op::Prim(primitive)
                    if primitive.kind == PrimKind::Rect && primitive.index as usize == painted =>
                {
                    assert_eq!(layer_depth, 0);
                }
                _ => {}
            }
        }
        assert!(lane.consumer_areas().contains(&bounds));
        lane.build((300, 160), 1.0, 1.0, 1.0, None, |_| {
            page(true, false).into()
        });
        assert_eq!(lane.reconciler.resolve(&popup), Ok(popup_id));
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, popup_id),
            Some(bounds)
        );
        lane.build((300, 160), 1.0, 2.0, 1.0, None, |_| page(true, true).into());
        assert_eq!(
            ui_core::render::transform::template_bounds(
                &lane.reconciler,
                lane.reconciler.resolve(&anchor).unwrap()
            ),
            None
        );
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, popup_id),
            Some(Rect::new(50.0, 85.0, 80.0, 30.0))
        );
    }

    #[test]
    fn constrained_popup_reflows_scroll_content_on_the_available_anchor_side() {
        use ui_core::layout::Presentation;
        use ui_core::layout::engine::LayoutStore;
        use ui_core::{ElementRef, Popup, Rect, Size};

        let mut frame = lane(".fixed { flex-shrink: 0; }");
        let anchor = ElementRef::new();
        let popup = ElementRef::new();
        let scroller = ElementRef::new();
        let content = ElementRef::new();
        let page = |top, presentation| {
            View::column()
                .fill()
                .child(View::column().height(top).class("fixed"))
                .child(
                    View::column()
                        .bind(&anchor)
                        .width(100.0)
                        .height(20.0)
                        .class("fixed"),
                )
                .child(
                    Popup::new(&anchor)
                        .bind(&popup)
                        .constrain_to_bounds(true)
                        .presentation(presentation)
                        .child(
                            View::column()
                                .bind(&scroller)
                                .node_id(Id::str("constrained-scroll"))
                                .scroll_config(ui_core::input::scroll::ScrollConfig {
                                    wheel_smoothing: Some(
                                        ui_core::input::scroll::WheelSmoothing::Off,
                                    ),
                                    edge_effect: Some(ui_core::input::scroll::EdgeEffect::None),
                                    ..Default::default()
                                })
                                .clip(ui_core::layout::Clip {
                                    x: ui_core::layout::Overflow::Hidden,
                                    y: ui_core::layout::Overflow::Scroll,
                                })
                                .sense(ui_core::Sense::SCROLL_OWNED)
                                .child(
                                    View::column()
                                        .bind(&content)
                                        .width(150.0)
                                        .height(600.0)
                                        .class("fixed"),
                                ),
                        ),
                )
        };
        for (top, expected) in [
            (20.0, Rect::new(0.0, 40.0, 150.0, 160.0)),
            (150.0, Rect::new(0.0, 0.0, 150.0, 150.0)),
        ] {
            frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
                page(top, Presentation::Parent).into()
            });
            let node = frame.reconciler.resolve(&popup).unwrap();
            assert_eq!(frame.reconciler.view(node).unwrap().rect, expected);
            let scroll = frame.reconciler.resolve(&scroller).unwrap();
            assert_eq!(
                frame.reconciler.view(scroll).unwrap().rect.size,
                expected.size
            );
            let body = frame.reconciler.resolve(&content).unwrap();
            assert_eq!(
                frame.reconciler.view(body).unwrap().rect.size,
                Size::new(150.0, 600.0)
            );
            let position = expected.center();
            assert!(frame.handle_at(&ui_core::Event::wheel(position, 1000.0), 1.0));
            frame.build((300, 200), 1.0, 1.0, 1.0, Some(position), |_| {
                page(top, Presentation::Parent).into()
            });
            assert_eq!(
                frame.scrolls[&Id::str("constrained-scroll")].offset.y,
                600.0 - expected.size.h,
                "a short popup must scroll to its last content pixel"
            );
            assert_eq!(
                frame.reconciler.view(body).unwrap().rect.max_y(),
                expected.max_y(),
                "the final content pixel must be placed at the viewport end"
            );
            assert!(frame.handle_at(&ui_core::Event::wheel(position, -1000.0), 2.0));
            frame.build((300, 200), 1.0, 2.0, 1.0, Some(position), |_| {
                page(top, Presentation::Parent).into()
            });
            assert_eq!(frame.scrolls[&Id::str("constrained-scroll")].offset.y, 0.0);
            assert_eq!(
                frame.reconciler.view(body).unwrap().rect.min_y(),
                expected.min_y()
            );
        }
        frame.set_panel_surfaces(true);
        frame.set_output_bounds(Some(Rect::new(-50.0, -100.0, 400.0, 600.0)));
        frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            page(150.0, Presentation::Platform).into()
        });
        let node = frame.reconciler.resolve(&popup).unwrap();
        assert_eq!(
            frame.platform_panels()[0].rect,
            Rect::new(0.0, 170.0, 150.0, 330.0)
        );
        let configured = Rect::new(5.0, -80.0, 140.0, 230.0);
        assert!(frame.configure_popup(node, configured));
        assert!(
            !frame.configure_popup(node, configured),
            "unchanged configure must settle"
        );
        frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            page(150.0, Presentation::Platform).into()
        });
        assert_eq!(frame.platform_panels()[0].rect, configured);
        let scroll = frame.reconciler.resolve(&scroller).unwrap();
        assert_eq!(
            frame.reconciler.view(scroll).unwrap().rect.size,
            configured.size
        );
        frame.set_panel_presentation(node, false);
        assert!(
            frame.reconciler.has_pending_layout(),
            "refusal must reflow into the parent"
        );
        frame.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            page(150.0, Presentation::Platform).into()
        });
        assert_eq!(
            frame.reconciler.view(node).unwrap().rect,
            Rect::new(0.0, 0.0, 150.0, 150.0)
        );
    }

    #[test]
    fn a_platform_popup_paints_in_parent_until_its_surface_is_bound() {
        use ui_core::layout::Presentation;
        use ui_core::{ElementRef, Popup};

        let mut lane = lane("");
        lane.set_panel_surfaces(true);
        let surface = ElementRef::new();
        let page = || {
            Popup::new(Point::new(10.0, 20.0))
                .key("platform-surface")
                .bind(&surface)
                .presentation(Presentation::Platform)
                .width(80.0)
                .height(40.0)
                .background_color(ui_core::Color::rgb(0.8, 0.1, 0.1))
                .child(View::column().width(80.0).height(40.0))
        };

        lane.build((300, 160), 1.0, 0.0, 0.0, None, |_| {
            View::column().fill().child(page()).into()
        });
        let node = lane.reconciler.resolve(&surface).unwrap();
        let panel = lane.platform_panels().first().unwrap();
        assert_eq!(panel.node, node);
        assert_eq!(panel.rect, ui_core::Rect::new(10.0, 20.0, 80.0, 40.0));
        assert!(!lane.panel_painted(node));
        assert!(
            !lane.surface.resolved().owners.rects.contains(&node),
            "an unanswered platform request must be held back from the parent"
        );

        lane.set_panel_presentation(node, true);
        lane.build((300, 160), 1.0, 0.1, 0.1, None, |_| {
            View::column().fill().child(page()).into()
        });
        assert!(lane.panel_painted(node));
        assert!(!lane.surface.resolved().owners.rects.contains(&node));

        lane.set_panel_presentation(node, false);
        lane.build((300, 160), 1.0, 0.2, 0.1, None, |_| {
            View::column().fill().child(page()).into()
        });
        assert!(!lane.panel_painted(node));
        assert!(
            lane.surface.resolved().owners.rects.contains(&node),
            "a refused surface falls back to the parent"
        );
    }

    #[test]
    fn a_nested_platform_popup_belongs_to_the_outer_panel_surface() {
        use ui_core::layout::{OverlayAlign, Presentation, Side};
        use ui_core::{ElementRef, Popup};

        for presentation in [Presentation::Platform, Presentation::Window] {
            for interactive in [true, false] {
                let mut lane = lane("");
                lane.set_panel_surfaces(true);
                let outer = ElementRef::new();
                let header = ElementRef::new();
                let inner = ElementRef::new();
                let page = || {
                    let child = if interactive {
                        Popup::new(&header)
                    } else {
                        Popup::tooltip(&header)
                    };
                    View::column().fill().child(
                        Popup::new(Point::new(20.0, 20.0))
                            .bind(&outer)
                            .prefer_presentation(presentation)
                            .width(100.0)
                            .height(80.0)
                            .child(View::column().bind(&header).width(100.0).height(28.0))
                            .child(
                                child
                                    .bind(&inner)
                                    .side(Side::Right)
                                    .align(OverlayAlign::Start)
                                    .width(120.0)
                                    .height(60.0)
                                    .background_color(ui_core::Color::WHITE),
                            ),
                    )
                };
                lane.build((300, 160), 1.0, 0.0, 0.0, None, |_| page().into());
                let outer_node = lane.reconciler.resolve(&outer).unwrap();
                let inner_node = lane.reconciler.resolve(&inner).unwrap();
                assert_eq!(lane.platform_panels().len(), 2);
                assert_eq!(lane.panel_parent(inner_node), Some(outer_node));
                let child = lane
                    .platform_panels()
                    .iter()
                    .find(|panel| panel.node == inner_node)
                    .unwrap();
                assert!(
                    !child.window,
                    "a child inherits popup hosting, not a window role"
                );
                assert_eq!(child.interactive, interactive);

                lane.set_panel_presentation(outer_node, true);
                lane.set_panel_presentation(inner_node, false);
                lane.build((300, 160), 1.0, 0.1, 0.1, None, |_| page().into());
                assert!(!lane.surface.resolved().owners.rects.contains(&inner_node));
                let (_, list, _) = lane
                    .panel_views
                    .iter()
                    .find(|(node, _, _)| *node == outer_node)
                    .unwrap();
                assert!(
                    list.owners.rects.contains(&inner_node),
                    "refused child paints into its actual host"
                );

                lane.set_panel_surfaces(false);
                lane.build((300, 160), 1.0, 0.2, 0.1, None, |_| page().into());
                assert!(lane.platform_panels().is_empty());
                assert!(lane.surface.resolved().owners.rects.contains(&inner_node));
            }
        }
    }

    #[test]
    fn a_viewport_centered_popup_lands_at_the_viewport_centre() {
        use ui_core::{ElementRef, Popup, Rect};

        let mut lane = lane("");
        let popup = ElementRef::new();
        lane.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            View::column()
                .fill()
                .child(
                    Popup::centered()
                        .bind(&popup)
                        .child(View::column().width(120.0).height(80.0)),
                )
                .into()
        });
        let node = lane.reconciler.resolve(&popup).unwrap();
        assert_eq!(
            ui_core::render::transform::template_bounds(&lane.reconciler, node),
            Some(Rect::new(90.0, 60.0, 120.0, 80.0))
        );
    }

    #[test]
    fn a_window_popup_records_its_window_title() {
        use ui_core::layout::Presentation;
        use ui_core::{ElementRef, Popup};

        let mut lane = lane("");
        lane.set_panel_surfaces(true);
        let panel = ElementRef::new();
        lane.build((300, 200), 1.0, 0.0, 0.0, None, |_| {
            Popup::centered()
                .bind(&panel)
                .presentation(Presentation::Window)
                .window_title("Properties")
                .modal(true)
                .child(View::column().width(120.0).height(80.0))
                .into()
        });
        let platform_panel = lane.platform_panels().first().expect("a window panel");
        assert!(platform_panel.window);
        assert!(platform_panel.modal);
        assert_eq!(platform_panel.title.as_deref(), Some("Properties"));
    }

    #[test]
    fn popup_editor_geometry_and_scroll_chaining_share_the_visual_root() {
        use ui_core::layout::Fit;
        use ui_core::{ElementRef, Popup};

        let mut scrolling = self::lane(
            ".outer { width: 200px; height: 50px; overflow-y: auto; \
             transform: translateX(30px) scale(1.5); transform-origin: left top; } \
             .surface { width: 120px; height: 40px; overflow-y: auto; } \
             .editor { width: 90px; height: 30px; padding: 2px; }",
        );
        let field = ElementRef::new();
        let scroller = ElementRef::new();
        scrolling.build((400, 200), 1.0, 0.0, 0.0, None, |cx| {
            cx.request_focus(Id::str("promoted-editor"));
            View::column()
                .fill()
                .child(
                    View::column()
                        .class("outer")
                        .bind(&scroller)
                        .child(View::column().height(200.0))
                        .child(
                            Popup::new(Point::new(180.0, 90.0))
                                .class("surface")
                                .fit(Fit::NONE)
                                .child(
                                    ui_core::TextInput::new()
                                        .bind(&field)
                                        .node_id(Id::str("promoted-editor"))
                                        .class("editor")
                                        .text_value("abc"),
                                )
                                .child(View::column().height(100.0)),
                        ),
                )
                .into()
        });
        let owner = scrolling.reconciler.resolve(&field).unwrap();
        assert_eq!(scrolling.router.focused(), Some(owner));
        let editor_bounds =
            ui_core::render::transform::template_bounds(&scrolling.reconciler, owner).unwrap();
        let ime = scrolling.ime_state();
        assert!(ime.enabled);
        let caret = ime.cursor.unwrap();
        assert!(editor_bounds.contains(caret.center()));
        let primitive = scrolling.surface.text_primitive(owner).unwrap();
        let selection = scrolling
            .reconciler
            .editor(owner)
            .unwrap()
            .with(|editor| editor.value().selection.position());
        let expected = scrolling
            .surface
            .text()
            .borrow_mut()
            .caret_rect(primitive, selection, 1.0)
            .unwrap();
        let expected = primitive
            .zoom
            .unwrap_or(ui_core::render::draw::Transform::IDENTITY)
            .apply_rect(expected);
        assert!((caret.origin.x - expected.origin.x).abs() < 0.001);
        assert!((caret.origin.y - expected.origin.y).abs() < 0.001);
        assert!((caret.size.w - expected.size.w).abs() < 0.001);
        assert!((caret.size.h - expected.size.h).abs() < 0.001);
        let geometry = scrolling.editor_geometry.get(&owner).unwrap();
        let pointer = geometry.transform.apply_point(
            scrolling
                .surface
                .text()
                .borrow_mut()
                .caret_rect(&geometry.text, selection, 1.0)
                .unwrap()
                .center(),
        );
        let position = scrolling.editor_pointer_position(owner, pointer, 1.0);
        let version = scrolling.surface.text().borrow().version();
        scrolling.surface.paint(|list, _| list.clear());
        scrolling.refresh_editor_geometry();
        scrolling.update_editor_viewports(1.0);
        scrolling.update_ime(1.0);
        assert_eq!(scrolling.ime_state(), ime);
        assert_eq!(
            scrolling.editor_pointer_position(owner, pointer, 1.0),
            position
        );
        assert_eq!(scrolling.surface.text().borrow().version(), version);
        assert!(scrolling.surface.text_primitive(owner).is_none());
        let popup_root = scrolling.reconciler.node(owner).unwrap().parent.unwrap();
        let outer = scrolling.reconciler.resolve(&scroller).unwrap();
        let (_, extent, viewport) = scrolling.scroll_range(outer).unwrap();
        assert!(extent.h > viewport.h);
        assert_eq!(
            scrolling.wheel_start(Point::new(290.0, 120.0)),
            Some(popup_root)
        );
        scrolling.scroll_chain(
            popup_root,
            Point::new(0.0, 500.0),
            crate::scroll::ScrollGesture::Wheel(ui_core::input::scroll::ScrollInput::default()),
            0.0,
        );
        let outer_route = TemplateFrame::scroll_key(scrolling.reconciler.node(outer).unwrap());
        assert!(
            scrolling
                .scrolls
                .get(&outer_route)
                .is_none_or(|state| state.offset.y == 0.0)
        );
        scrolling.reveal_rect(
            owner,
            ui_core::Rect::new(500.0, 500.0, 10.0, 10.0),
            ui_core::input::scroll::ScrollBehavior::Instant,
            0.0,
        );
        assert!(
            scrolling
                .scrolls
                .get(&outer_route)
                .is_none_or(|state| state.offset.y == 0.0)
        );
        assert_eq!(scrolling.scroll_range(outer).unwrap().1.h, 200.0);
    }

    #[test]
    fn popup_layers_keep_activation_order_and_retire_without_input() {
        use ui_core::layout::Fit;
        use ui_core::{ElementRef, Popup, Rect};

        let mut stacked = self::lane(
            ".surface { width: 50%; height: 40px; background-color: red; } \
             .surface-leave-active { transition: opacity 1s linear; } \
             .surface-leave-to { opacity: 0; } \
             .fixed { position: fixed; left: 10px; top: 5px; width: 10px; height: 10px; }",
        );
        let first = ElementRef::new();
        let second = ElementRef::new();
        let fixed = ElementRef::new();
        let build = |reverse: bool, shown: bool| {
            let first = Popup::new(Point::new(50.0, 50.0))
                .key("first")
                .bind(&first)
                .class("surface")
                .fit(Fit::NONE)
                .child(View::column().class("fixed").bind(&fixed));
            let second = Popup::new(Point::new(50.0, 50.0))
                .key("second")
                .bind(&second)
                .class("surface")
                .fit(Fit::NONE)
                .transition_classes(ui_core::view::TransitionClasses::named("surface"));
            let root = View::column().width(20.0).height(20.0);
            if reverse {
                root.child_if(shown, || second).child(first)
            } else {
                root.child(first).child(second)
            }
        };
        let point = Point::new(100.0, 70.0);
        stacked.build((300, 160), 1.0, 0.0, 0.0, None, |_| {
            build(false, true).into()
        });
        let first_id = stacked.reconciler.resolve(&first).unwrap();
        let second_id = stacked.reconciler.resolve(&second).unwrap();
        let first_bounds =
            ui_core::render::transform::template_bounds(&stacked.reconciler, first_id);
        assert_eq!(first_bounds, Some(Rect::new(50.0, 50.0, 150.0, 40.0)));
        assert_eq!(
            ui_core::render::transform::template_bounds(
                &stacked.reconciler,
                stacked.reconciler.resolve(&fixed).unwrap()
            ),
            Some(Rect::new(10.0, 5.0, 10.0, 10.0))
        );
        assert_eq!(
            ui_core::input::hit::hit_test_template(&stacked.reconciler, point),
            Some(second_id)
        );
        stacked.build((300, 160), 1.0, 0.1, 0.1, None, |_| {
            build(true, true).into()
        });
        assert_eq!(
            ui_core::input::hit::hit_test_template(&stacked.reconciler, point),
            Some(second_id)
        );
        stacked.build((300, 160), 1.0, 0.2, 0.1, None, |_| {
            build(true, false).into()
        });
        assert_eq!(
            ui_core::input::hit::hit_test_template(&stacked.reconciler, point),
            Some(first_id)
        );
        assert_eq!(
            ui_core::render::transform::template_bounds(&stacked.reconciler, second_id),
            None
        );
        assert!(stacked.reconciler.node(second_id).is_some());
        let mut list = ui_core::render::draw::DrawList::new(Rect::new(0.0, 0.0, 300.0, 160.0));
        ui_core::render::draw::paint_reconciler_into(
            &mut list,
            &stacked.reconciler,
            Rect::new(0.0, 0.0, 300.0, 160.0),
        );
        assert_eq!(list.owners.rects.as_slice(), &[first_id, second_id]);
        assert_eq!(list.prims.rects[1].rect, first_bounds.unwrap());
        stacked.build((300, 160), 1.0, 0.3, 0.1, None, |_| {
            build(true, false).into()
        });
        stacked.build((300, 160), 1.0, 1.4, 1.1, None, |_| {
            build(true, false).into()
        });
        assert!(stacked.reconciler.node(second_id).is_none());
    }

    #[test]
    fn custom_token_changes_reach_layout_through_a_non_consuming_parent() {
        let mut lane = lane(
            ".root { --size: 28px; } .root:hover { --size: 40px; } \
             .middle { --derived: var(--size); } \
             .leaf { width: var(--derived); height: 10px; }",
        );
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column().fill().class("root").child(
                    View::column()
                        .width(100.0)
                        .height(30.0)
                        .class("middle")
                        .child(View::column().class("leaf")),
                ),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let middle = lane.reconciler.node(root).unwrap().children[0];
        let leaf = lane.reconciler.node(middle).unwrap().children[0];
        assert_eq!(
            lane.reconciler.node(leaf).unwrap().visual_rect().size.w,
            28.0
        );
        let pointer = Point::new(150.0, 80.0);
        lane.handle(&ui_core::Event::PointerMoved { pos: pointer });
        lane.build((200, 100), 1.0, 1.0, 0.0, Some(pointer), |_| {
            panic!("a token update must not rebuild the retained view")
        });
        assert_eq!(
            lane.reconciler.node(leaf).unwrap().visual_rect().size.w,
            40.0
        );
    }

    /// A sheet width narrower than the parent must cap the paragraph's line length;
    /// the leaf's box is not enough if the text still wraps at the parent's width.
    #[test]
    fn a_sheet_width_wraps_text_inside_the_declared_box() {
        let mut lane = lane(".clamp { width: calc(50% - 80px); }");
        lane.build((600, 200), 1.0, 0.0, 0.0, None, |_| {
            View::from(View::column().fill().child(
                View::text("one two three four five six seven eight nine ten").class("clamp"),
            ))
        });
        let root = lane.reconciler.root().expect("root");
        let label = lane.reconciler.node(root).expect("root node").children[0];
        let rect = lane.reconciler.node(label).expect("label").visual_rect();
        assert_eq!(
            rect.size.w, 220.0,
            "sheet width must size the text leaf: {rect:?}"
        );
        assert!(rect.size.h > 30.0, "text must wrap inside 220px: {rect:?}");
    }

    /// `visibility: hidden` keeps the box in layout and suppresses only its own paint;
    /// a descendant that says `visible` still draws.
    #[test]
    fn a_hidden_box_paints_only_its_visible_descendants() {
        let mut lane = lane(
            ".parent { visibility: hidden; background-color: #ff0000; }
             .child { visibility: visible; background-color: #00ff00; }",
        );
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column()
                    .class("parent")
                    .width(120.0)
                    .height(80.0)
                    .child(View::column().class("child").width(40.0).height(30.0)),
            )
        });
        let parent = lane.reconciler.root().expect("root");
        let child = lane.reconciler.node(parent).expect("parent").children[0];
        let parent_rect = lane.reconciler.node(parent).expect("parent").visual_rect();
        let child_box = lane.reconciler.node(child).expect("child").visual_rect();
        assert_eq!(
            parent_rect.size,
            ui_core::Size::new(120.0, 80.0),
            "hiding must not collapse the layout box"
        );

        let viewport = ui_core::Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut list = ui_core::render::draw::DrawList::new(viewport);
        ui_core::render::draw::paint_reconciler_into(&mut list, &lane.reconciler, viewport);
        assert!(
            !list.prims.rects.iter().any(|rect| rect.rect == parent_rect),
            "the hidden parent's background must not reach the draw list"
        );
        let child_rect = list
            .prims
            .rects
            .iter()
            .find(|rect| rect.rect == child_box)
            .expect("the visible descendant still paints");
        assert_eq!(
            child_rect.fill,
            ui_core::Color::from_rgba8(0x00, 0xff, 0x00, 255)
        );
    }

    /// A hidden node is not a pointer target, but its visible descendants keep theirs.
    #[test]
    fn a_hidden_node_takes_no_pointer_but_its_visible_child_does() {
        let mut lane = lane(
            ".parent { visibility: hidden; }
             .child { visibility: visible; }",
        );
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::column()
                    .class("parent")
                    .width(120.0)
                    .height(80.0)
                    .child(View::column().class("child").width(40.0).height(30.0)),
            )
        });
        let parent = lane.reconciler.root().expect("root");
        let child = lane.reconciler.node(parent).expect("parent").children[0];
        let parent_rect = lane.reconciler.node(parent).expect("parent").visual_rect();
        let child_rect = lane.reconciler.node(child).expect("child").visual_rect();
        let hidden_point = Point::new(parent_rect.origin.x + 100.0, parent_rect.origin.y + 60.0);
        assert_eq!(
            ui_core::input::hit::hit_test_template(&lane.reconciler, hidden_point),
            None,
            "the hidden box takes nothing itself"
        );
        assert_eq!(
            ui_core::input::hit::hit_test_template(&lane.reconciler, child_rect.center()),
            Some(child),
            "the visible descendant remains hittable"
        );
        assert_eq!(
            ui_core::input::hit::cursor_hit_test_template(&lane.reconciler, child_rect.center()),
            Some(child)
        );
    }

    /// The hidden node's own cursor declaration does not shape the pointer.
    #[test]
    fn a_hidden_node_does_not_shape_the_pointer() {
        let mut lane = lane(".parent { visibility: hidden; cursor: text; }");
        lane.build(
            (200, 100),
            1.0,
            0.0,
            0.0,
            Some(Point::new(10.0, 10.0)),
            |_| View::from(View::column().class("parent").width(120.0).height(80.0)),
        );
        assert_eq!(lane.cursor(), CursorShape::Arrow);
    }

    /// `background-image` must reach the box primitive as a gradient, not just stay
    /// a parsed value in the sheet.
    #[test]
    fn sheet_background_gradient_reaches_the_box() {
        let mut lane =
            lane(".box { background-image: linear-gradient(to right, #102030, #405060); }");
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(View::column().class("box").width(100.0).height(20.0))
        });
        let root = lane.reconciler.root().expect("root");
        let node = lane.reconciler.node(root).expect("box");
        let viewport = ui_core::Rect::new(0.0, 0.0, 200.0, 100.0);
        let mut list = ui_core::render::draw::DrawList::new(viewport);
        ui_core::render::draw::paint_reconciler_into(&mut list, &lane.reconciler, viewport);
        let rect = list
            .prims
            .rects
            .iter()
            .find(|rect| rect.rect == node.visual_rect())
            .expect("the box paints a rect");
        let gradient = rect.gradient.expect("the sheet's gradient reaches paint");
        assert_eq!(
            (gradient.from, gradient.to, gradient.axis, gradient.stops,),
            (
                ui_core::Color::from_rgba8(0x10, 0x20, 0x30, 255),
                ui_core::Color::from_rgba8(0x40, 0x50, 0x60, 255),
                ui_core::render::draw::GradientAxis::Horizontal,
                (0.0, 1.0),
            ),
            "the gradient must keep its stops and axis"
        );
    }

    #[test]
    fn a_zero_basis_split_keeps_long_cards_inside_the_window() {
        let mut lane = lane(
            ".page { padding: 26px; } .split { flex-grow: 1; flex-basis: 0; min-width: 0; }
             .card { padding: 16px; min-width: 0; }",
        );
        lane.build((1000, 760), 1.0, 0.0, 0.0, None, |_| {
            let body = "one two three four five six seven eight nine ten eleven twelve \
                        thirteen fourteen fifteen sixteen";
            View::from(
                View::column().fill().class("page").child(
                    View::row()
                        .fill()
                        .gap(16.0)
                        .child(
                            View::column()
                                .class("split")
                                .gap(16.0)
                                .child(View::column().class("card").child(View::text(body))),
                        )
                        .child(
                            View::column()
                                .class("split")
                                .gap(16.0)
                                .child(View::column().class("card").child(View::text(body))),
                        ),
                ),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let page = lane.reconciler.node(root).expect("root node").visual_rect();
        let row = lane.reconciler.node(root).expect("root node").children[0];
        let children = lane.reconciler.node(row).expect("row").children.clone();
        let left = lane
            .reconciler
            .node(children[0])
            .expect("left")
            .visual_rect();
        let right = lane
            .reconciler
            .node(children[1])
            .expect("right")
            .visual_rect();
        assert_eq!(
            left.size.w, right.size.w,
            "zero-basis siblings split evenly"
        );
        assert!(
            right.max_x() <= 1000.0,
            "the right column must stay inside the window: right={right:?}, left={left:?}, page={page:?}"
        );
    }

    /// A stack's per-axis alignment reaches the layout, not just the container's own API.
    #[test]
    fn a_view_stack_aligns_its_children_in_the_content_box() {
        use ui_core::layout::OverlayAlign;

        let mut lane = lane("");
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::stack()
                    .fill()
                    .stack_align_axes(OverlayAlign::End, OverlayAlign::Center)
                    .child(View::column().width(20.0).height(20.0)),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let child = lane.reconciler.node(root).expect("root node").children[0];
        let rect = lane.reconciler.node(child).expect("child").visual_rect();
        assert_eq!((rect.min_x(), rect.min_y()), (180.0, 40.0));
    }

    /// A sheet's gap must reach the solver, not just the style sink.
    #[test]
    fn sheet_gap_reaches_layout() {
        let mut lane = lane(".row { gap: 10px; }");
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::row()
                    .fill()
                    .class("row")
                    .child(View::column().width(20.0).height(20.0))
                    .child(View::column().width(20.0).height(20.0)),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let second = lane.reconciler.node(root).expect("root node").children[1];
        let rect = lane.reconciler.node(second).expect("second").visual_rect();
        assert_eq!(rect.min_x(), 30.0);
    }

    /// A child's own alignment wins over the stack's, the way `align-self` does in CSS.
    #[test]
    fn a_stack_child_overrides_the_stack_alignment() {
        use ui_core::layout::Align;

        let mut lane = lane("");
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::from(
                View::stack().fill().child(
                    View::column()
                        .width(20.0)
                        .height(20.0)
                        .justify_self(Align::End)
                        .align(Align::Center),
                ),
            )
        });
        let root = lane.reconciler.root().expect("root");
        let child = lane.reconciler.node(root).expect("root node").children[0];
        let rect = lane.reconciler.node(child).expect("child").visual_rect();
        assert_eq!((rect.min_x(), rect.min_y()), (180.0, 40.0));
    }

    /// `pointer-events: none` hides the overlay's own cursor; the control below answers.
    #[test]
    fn a_pass_through_overlay_shows_the_cursor_below_it() {
        let mut lane = lane(
            "@button { cursor: pointer; } \
             .pass-through { pointer-events: none; }",
        );
        lane.build(
            (200, 100),
            1.0,
            0.0,
            0.0,
            Some(Point::new(100.0, 50.0)),
            |_| {
                View::from(
                    View::stack()
                        .fill()
                        .child(
                            View::row().fill().child(
                                View::row()
                                    .role(ui_core::view::Role::BUTTON)
                                    .child(View::text("press"))
                                    .grow(),
                            ),
                        )
                        .child(View::text("none").fill().class("pass-through")),
                )
            },
        );
        assert_eq!(lane.cursor(), CursorShape::PointingHand);
    }

    #[test]
    fn the_wheel_moves_an_engine_owned_scroller() {
        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 400px; }",
        );
        let content_height = std::cell::Cell::new(400.0);
        let view = || {
            View::from(
                View::column()
                    .fill()
                    .class("page")
                    .child(View::column().class("content").height(content_height.get())),
            )
        };
        let pointer = Point::new(50.0, 50.0);
        lane.build((200, 100), 1.0, 0.0, 0.0, Some(pointer), |_| view());
        let page = lane.reconciler.root().expect("root");
        let content = lane.reconciler.node(page).expect("page").children[0];
        let content_y = |lane: &TemplateFrame| {
            lane.reconciler
                .node(content)
                .unwrap()
                .visual_rect()
                .origin
                .y
        };
        assert_eq!(
            lane.reconciler
                .node(content)
                .expect("content")
                .visual_rect()
                .origin
                .y,
            0.0
        );

        assert!(lane.handle(&ui_core::Event::Scroll {
            pos: pointer,
            delta: Point::new(0.0, 120.0),
            input: Default::default(),
        }));
        assert!(lane.has_pending_update(), "the wheel owes a frame");
        lane.build((200, 100), 1.0, 0.1, 0.1, Some(pointer), |_| view());
        assert_eq!(
            lane.reconciler
                .node(content)
                .expect("content")
                .visual_rect()
                .origin
                .y,
            -120.0
        );

        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 10.0));
        assert!(
            lane.is_animating(),
            "a detent starts smooth motion after idle"
        );
        lane.build((200, 100), 1.0, 10.0, 0.0, Some(pointer), |_| view());
        assert_eq!(
            content_y(&lane),
            -120.0,
            "the first frame starts from the painted position, not the idle clock"
        );
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 60.0), 10.05));
        lane.build((200, 100), 1.0, 10.10, 0.05, Some(pointer), |_| view());
        let midway = content_y(&lane);
        assert!(midway < -120.0 && midway > -220.0, "still moving: {midway}");
        lane.build((200, 100), 1.0, 11.0, 0.9, Some(pointer), |_| view());
        assert_eq!(
            content_y(&lane),
            -220.0,
            "new detents add to the destination, not the unfinished position"
        );
        assert!(!lane.is_animating());

        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, -100.0), 12.0));
        assert!(lane.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(0.0, -5.0),
                input: ui_core::input::scroll::ScrollInput {
                    precision: ui_core::input::scroll::ScrollPrecision::Precise,
                    ..Default::default()
                },
            },
            12.0
        ));
        lane.build((200, 100), 1.0, 12.0, 0.0, Some(pointer), |_| view());
        assert_eq!(
            content_y(&lane),
            -215.0,
            "precise input cancels the destination and follows the current position"
        );
        assert!(
            !lane.is_animating(),
            "precise input adds no smoothing or momentum"
        );

        lane.anim
            .set_motion(ui_core::MotionPreference::new(true, 1.0));
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, -15.0), 13.0));
        lane.build((200, 100), 1.0, 13.0, 0.0, Some(pointer), |_| view());
        assert_eq!(content_y(&lane), -200.0);
        assert!(
            !lane.is_animating(),
            "reduced motion lands without another frame"
        );

        lane.anim.set_motion(ui_core::MotionPreference::default());
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 60.0), 14.0));
        content_height.set(110.0);
        lane.build((200, 100), 1.0, 14.1, 0.1, Some(pointer), |_| view());
        assert_eq!(content_y(&lane), -10.0);
        assert!(
            !lane.is_animating(),
            "a shrunken range cannot keep an unreachable target"
        );

        content_height.set(400.0);
        lane.build((200, 100), 1.0, 15.0, 0.9, Some(pointer), |_| view());
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 15.1));
        lane.build((200, 100), 1.0, 15.2, 0.1, Some(pointer), |_| {
            View::column().fill().into()
        });
        assert!(
            !lane.is_animating(),
            "an unmounted scroller releases frame demand"
        );
        assert!(lane.scrolls.is_empty());

        use ui_core::input::scroll::{PanButtons, ScrollConfig};
        let mut pan_lane = self::lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { width: 200px; height: 600px; flex-shrink: 0; }",
        );
        let clicks = Rc::new(std::cell::Cell::new(0));
        let pan_config = ui_core::Signal::new(
            pan_lane.signals(),
            Id::str("pan-config"),
            ScrollConfig::default,
        );
        let protected =
            ui_core::Signal::new(pan_lane.signals(), Id::str("pan-protected"), || false);
        let pan_view = || {
            let clicks = Rc::clone(&clicks);
            View::column()
                .class("page")
                .node_id(Id::str("page"))
                .scroll_config_signal(pan_config.clone())
                .child(
                    View::column()
                        .class("content")
                        .sense(if protected.get() {
                            ui_core::Sense::SELECT
                        } else {
                            ui_core::Sense::CLICK
                        })
                        .on(ui_core::input::handlers::EventKind::Click, move |_| {
                            clicks.set(clicks.get() + 1)
                        }),
                )
                .into()
        };
        let press = ui_core::Event::PointerPressed {
            pos: Point::new(50.0, 80.0),
            button: ui_core::PointerButton::Primary,
        };
        let release = |vertical| ui_core::Event::PointerReleased {
            pos: Point::new(50.0, vertical),
            button: ui_core::PointerButton::Primary,
        };
        let movement = ui_core::Event::PointerMoved {
            pos: Point::new(50.0, 20.0),
        };
        pan_lane.build((200, 100), 1.0, 20.0, 0.0, Some(pointer), |_| pan_view());
        pan_lane.handle_at(&press, 20.0);
        pan_lane.handle_at(&movement, 20.1);
        pan_lane.handle_at(&release(20.0), 20.1);
        assert!(
            pan_lane.scrolls.is_empty(),
            "ordinary desktop mouse dragging is opt-in"
        );
        pan_config.set(ScrollConfig {
            pan_buttons: Some(PanButtons::PRIMARY),
            kinetic_scrolling: Some(false),
            ..Default::default()
        });
        pan_lane.build((200, 100), 1.0, 21.0, 0.9, Some(pointer), |_| pan_view());
        pan_lane.handle_at(&press, 21.0);
        pan_lane.handle_at(&release(79.0), 21.01);
        assert_eq!(
            clicks.get(),
            1,
            "a pending pan below threshold remains a click"
        );
        pan_lane.handle_at(&press, 22.0);
        pan_lane.handle_at(&movement, 22.1);
        assert_eq!(
            pan_lane
                .scrolls
                .get(&Id::str("page"))
                .map(|state| state.offset.y),
            Some(60.0),
            "pan follows the pointer before release"
        );
        assert!(
            pan_lane.router.pressed().is_none(),
            "pan takeover clears pending activation"
        );
        let pan_root = pan_lane.reconciler.root().unwrap();
        let pan_child = pan_lane.reconciler.node(pan_root).unwrap().children[0];
        assert_eq!(
            pan_lane.apply_scroll_options(pan_child, Default::default(), 22.1),
            Err(ui_core::input::scroll::ScrollError::NotScrollable)
        );
        assert!(
            pan_lane.pan.is_some(),
            "a rejected scroll request cannot cancel another owner's pan"
        );
        pan_lane.handle_at(&release(-20.0), 22.2);
        assert_eq!(
            pan_lane.scrolls[&Id::str("page")].offset.y,
            100.0,
            "the captured owner receives the final point outside its viewport"
        );
        assert_eq!(clicks.get(), 1, "a pan must not synthesize a click");
        pan_lane.build((200, 100), 1.0, 22.3, 0.1, Some(pointer), |_| pan_view());
        protected.set(true);
        pan_lane.build((200, 100), 1.0, 23.0, 0.8, Some(pointer), |_| pan_view());
        pan_lane.handle_at(&press, 23.0);
        pan_lane.handle_at(&movement, 23.1);
        pan_lane.handle_at(&release(20.0), 23.1);
        assert_eq!(
            pan_lane.scrolls[&Id::str("page")].offset.y,
            100.0,
            "selection ownership wins over panning"
        );
        protected.set(false);
        pan_lane.build((200, 100), 1.0, 24.0, 0.9, Some(pointer), |_| pan_view());
        pan_lane.handle_at(&press, 24.0);
        pan_lane.handle_at(&movement, 24.1);
        assert_eq!(pan_lane.scrolls[&Id::str("page")].offset.y, 160.0);
        pan_config.set(ScrollConfig::default());
        pan_lane.build((200, 100), 1.0, 24.1, 0.0, Some(pointer), |_| pan_view());
        assert!(
            pan_lane.pan.is_none(),
            "live source disable cancels the capture at commit"
        );
        pan_lane.handle_at(&release(20.0), 24.1);
        assert_eq!(
            clicks.get(),
            1,
            "cancelling a source does not restore the old click"
        );
        pan_config.set(ScrollConfig {
            pan_buttons: Some(PanButtons::PRIMARY),
            ..Default::default()
        });
        pan_lane.build((200, 100), 1.0, 25.0, 0.9, Some(pointer), |_| pan_view());
        pan_lane.handle_at(&press, 25.0);
        pan_lane.handle_at(&movement, 25.05);
        pan_lane.handle_at(&release(20.0), 25.06);
        let landed = pan_lane.scrolls[&Id::str("page")].offset.y;
        assert!(
            pan_lane.is_animating(),
            "a fresh pointer release starts kinetic motion"
        );
        pan_lane.build((200, 100), 1.0, 25.16, 0.1, Some(pointer), |_| pan_view());
        assert!(
            pan_lane.scrolls[&Id::str("page")].offset.y > landed,
            "released content keeps moving without pointer events"
        );
        pan_lane.handle_at(&press, 25.16);
        let interrupted = pan_lane.scrolls[&Id::str("page")].offset.y;
        assert!(
            !pan_lane.is_animating(),
            "a press cancels travel before a pan can claim it"
        );
        pan_lane.handle_at(&movement, 25.21);
        pan_lane.handle_at(&release(20.0), 25.5);
        assert!(
            !pan_lane.is_animating(),
            "holding before release cannot reuse stale velocity"
        );
        assert!(pan_lane.scrolls[&Id::str("page")].offset.y >= interrupted);
        pan_lane.build((200, 100), 1.0, 26.0, 0.5, Some(pointer), |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 0.0);
            pan_view()
        });
        pan_lane.build((200, 100), 1.0, 26.0, 0.0, Some(pointer), |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 0.0);
            pan_view()
        });
        pan_lane.handle_at(&press, 26.0);
        pan_lane.handle_at(&movement, 26.05);
        pan_lane.handle_at(&release(20.0), 26.06);
        assert!(pan_lane.is_animating());
        pan_lane.build((200, 100), 1.0, 26.08, 0.02, Some(pointer), |_| pan_view());
        pan_config.set(ScrollConfig {
            pan_buttons: Some(PanButtons::PRIMARY),
            kinetic_scrolling: Some(false),
            ..Default::default()
        });
        let disabled_at = pan_lane.scrolls[&Id::str("page")].offset.y;
        pan_lane.build((200, 100), 1.0, 26.08, 0.0, Some(pointer), |_| pan_view());
        assert!(
            !pan_lane.is_animating(),
            "live kinetic disable cancels only synthetic travel"
        );
        assert_eq!(pan_lane.scrolls[&Id::str("page")].offset.y, disabled_at);

        use ui_core::input::scroll::{ScrollBehavior, ScrollOffset};
        let launch = || {
            let mut state = crate::scroll::ScrollState::default();
            state.offset = ScrollOffset { x: 30.0, y: 60.0 };
            state.sample_pan(ScrollOffset::default(), 0.05, 1.0);
            state.release_pan(1.0, true, ui_core::MotionPreference::default());
            state
        };
        let mut single_step = launch();
        single_step.advance(1.2, ui_core::MotionPreference::default());
        let mut subdivided = launch();
        subdivided.advance(1.05, ui_core::MotionPreference::default());
        subdivided.advance(1.1, ui_core::MotionPreference::default());
        subdivided.advance(1.2, ui_core::MotionPreference::default());
        assert_eq!(
            single_step.offset, subdivided.offset,
            "kinetic travel is analytic, independent of presentation steps"
        );
        single_step.constrain(ScrollOffset { x: 50.0, y: 500.0 }, 1.2);
        single_step.advance(2.0, ui_core::MotionPreference::default());
        single_step.constrain(ScrollOffset { x: 50.0, y: 500.0 }, 2.0);
        assert_eq!(
            single_step.offset.x, 50.0,
            "one axis stops at its own boundary"
        );
        assert!(single_step.offset.y > 250.0 && !single_step.is_animating());
        let mut reduced = launch();
        let before = reduced.offset;
        reduced.advance(1.1, ui_core::MotionPreference::new(true, 1.0));
        assert_eq!(
            reduced.offset, before,
            "reduced motion does not jump to a kinetic destination"
        );
        assert!(!reduced.is_animating());
        let mut replacement = launch();
        replacement.request(
            before,
            ScrollBehavior::Instant,
            1.0,
            ui_core::MotionPreference::default(),
        );
        replacement.advance(1.2, ui_core::MotionPreference::default());
        assert_eq!(
            replacement.offset, before,
            "programmatic requests replace kinetic motion"
        );
        let impact = || {
            let mut state = launch();
            state.constrain(ScrollOffset { x: 50.0, y: 100.0 }, 1.0);
            state.configure_feedback(ScrollOffset { x: 100.0, y: 100.0 }, (true, true));
            state
        };
        let mut single_impact = impact();
        single_impact.advance(1.1, ui_core::MotionPreference::default());
        let visual = single_impact.visual_offset();
        assert!(visual.x > 50.0 && visual.x <= 75.0);
        assert!(visual.y > 100.0 && visual.y <= 125.0);
        let mut split_impact = impact();
        for now in [1.02, 1.04, 1.07, 1.1] {
            split_impact.advance(now, ui_core::MotionPreference::default());
        }
        assert_eq!(
            single_impact.visual_offset(),
            split_impact.visual_offset(),
            "boundary impact uses the collision time, not the presentation time"
        );
        single_impact.configure_feedback(ScrollOffset { x: 100.0, y: 100.0 }, (false, true));
        assert_eq!(single_impact.visual_offset().x, 50.0);
        assert!(single_impact.visual_offset().y > 100.0);
        single_impact.advance(3.0, ui_core::MotionPreference::default());
        assert_eq!(single_impact.visual_offset(), single_impact.offset);
        assert!(!single_impact.is_animating());
        let mut forbidden_impact = impact();
        forbidden_impact.configure_feedback(ScrollOffset { x: 100.0, y: 100.0 }, (false, false));
        forbidden_impact.advance(1.1, ui_core::MotionPreference::default());
        assert_eq!(forbidden_impact.visual_offset(), forbidden_impact.offset);
        assert!(!forbidden_impact.is_animating());
    }

    #[test]
    fn display_and_edit_text_share_the_same_horizontal_origin() {
        use ui_core::render::draw::paint_reconciler_into;
        use ui_core::TextInput;

        let mut lane = lane("");
        lane.build((400, 200), 1.0, 0.0, 0.0, None, |_| {
            View::column()
                .gap(8.0)
                .child(View::text("Same text").class("inline"))
                .child(
                    TextInput::new()
                        .text_value("Same text")
                        .class("inline")
                        .height(22.0),
                )
                .into()
        });
        let viewport = ui_core::Rect::new(0.0, 0.0, 400.0, 200.0);
        let mut list = ui_core::render::draw::DrawList::new(viewport);
        paint_reconciler_into(&mut list, &lane.reconciler, viewport);
        let mut origins = Vec::new();
        for text in &list.prims.texts {
            if text
                .block
                .runs
                .iter()
                .any(|run| run.text == "Same text")
            {
                origins.push(text.origin.x);
            }
        }
        assert_eq!(origins.len(), 2, "both branches painted one run");
        assert_eq!(
            origins[0], origins[1],
            "display and edit must start at the same x"
        );
    }

    #[test]
    fn a_wheel_during_a_drag_scrolls_under_the_drag_pointer() {
        let mut lane = lane(
            ".page { width: 120px; height: 80px; margin: 40px; overflow-y: scroll; } \
             .tail { height: 400px; }",
        );
        let scroller = Id::str("drag-scroll");
        let view = || {
            View::column()
                .class("page")
                .node_id(scroller)
                .child(View::column().class("tail"))
                .into()
        };
        lane.build((200, 200), 1.0, 0.0, 0.0, None, |_| view());
        let _ = lane.handle_at(
            &Event::Dnd(ui_core::DndEvent::Entered {
                pos: Point::new(60.0, 60.0),
                types: vec!["text/plain".into()],
                effects: ui_core::DropEffects::ALL,
            }),
            1.0,
        );
        let before = lane
            .scrolls
            .get(&scroller)
            .map_or(0.0, |state| state.offset.y);
        assert!(lane.handle_at(&Event::wheel(Point::new(0.0, 0.0), 40.0), 1.1,));
        lane.build(
            (200, 200),
            1.0,
            1.2,
            1.0,
            Some(Point::new(60.0, 60.0)),
            |_| view(),
        );
        assert!(
            lane.scrolls
                .get(&scroller)
                .is_some_and(|state| state.offset.y > before),
            "the wheel uses the drag pointer, not a stale pointer position"
        );
    }

    #[test]
    fn nested_wheel_targets_spend_each_range_once_and_preserve_the_remainder_axis() {
        use ui_core::input::scroll::{ScrollInput, ScrollPrecision};

        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .strip { width: 200px; height: 50px; flex-shrink: 0; overflow-x: scroll; overflow-y: hidden; } \
             .wide { width: 250px; height: 50px; flex-shrink: 0; } \
             .tail { height: 300px; flex-shrink: 0; } \
             .contain { --boundary: contain; overscroll-behavior-x: var(--boundary); } \
             .stop { overscroll-behavior: var(--missing, none); } \
             .hidden { overflow-x: hidden; overscroll-behavior: none; } \
             .ordinary { overflow: visible; overscroll-behavior: none; } \
             .narrow { overscroll-behavior: none; } \
             .narrow > .wide { width: 200px; } \
             .both { overflow: scroll; overscroll-behavior: contain auto; } \
             .both > .wide { height: 100px; }",
        );
        let outer = Id::str("outer-scroll");
        let inner = Id::str("inner-scroll");
        let class = std::cell::Cell::new("");
        let view = || {
            View::column()
                .class("page")
                .node_id(outer)
                .child(
                    View::row()
                        .class("strip")
                        .class(class.get())
                        .node_id(inner)
                        .child(View::column().class("wide")),
                )
                .child(View::column().class("tail"))
                .into()
        };
        let pointer = Point::new(50.0, 25.0);
        lane.build((200, 100), 1.0, 0.0, 0.0, Some(pointer), |_| view());
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 1.0));
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 1.01));
        lane.build((200, 100), 1.0, 2.0, 0.99, Some(pointer), |_| view());
        assert_eq!(lane.scrolls[&inner].offset.x, 50.0);
        assert_eq!(
            lane.scrolls[&outer].offset.y, 30.0,
            "only 50 of the 80 input pixels fit the inner destination"
        );
        assert!(!lane.is_animating());

        for (index, boundary) in ["contain", "stop", "hidden", "narrow", "ordinary"]
            .into_iter()
            .enumerate()
        {
            let now = 3.0 + index as f64 * 4.0;
            class.set(boundary);
            lane.build((200, 100), 1.0, now, 1.0, Some(pointer), |cx| {
                cx.set_scroll(inner, 0.0, 0.0);
                cx.set_scroll(outer, 0.0, 0.0);
                view()
            });
            lane.handle_at(&ui_core::Event::wheel(pointer, 80.0), now + 1.0);
            lane.build((200, 100), 1.0, now + 2.0, 1.0, Some(pointer), |_| view());
            let expected = if boundary == "ordinary" { 80.0 } else { 0.0 };
            assert_eq!(
                lane.scrolls[&outer].offset.y, expected,
                "boundary {boundary} must use the actual scroll axis and ignore non-containers"
            );
            assert!(!lane.is_animating());
            if boundary == "stop" {
                assert!(
                    !lane.handle_at(&ui_core::Event::wheel(pointer, 80.0), now + 3.0),
                    "a boundary with no visible movement must not request a frame"
                );
            }
        }
        class.set("both");
        lane.build((200, 100), 1.0, 24.0, 1.0, Some(pointer), |cx| {
            cx.set_scroll(inner, 0.0, 0.0);
            cx.set_scroll(outer, 0.0, 0.0);
            view()
        });
        assert!(lane.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(80.0, 80.0),
                input: ScrollInput {
                    precision: ScrollPrecision::Precise,
                    ..ScrollInput::default()
                },
            },
            25.0,
        ));
        assert_eq!(
            lane.scrolls[&inner].offset,
            ui_core::cx::ScrollOffset { x: 50.0, y: 50.0 }
        );
        assert_eq!(
            lane.scrolls[&outer].offset.y, 30.0,
            "containing x must not suppress the independent y remainder"
        );

        use ui_core::input::scroll::{EdgeEffect, ScrollConfig, ScrollPhase, ScrollSource};
        let mut elastic = self::lane(
            ".page { width: 200px; height: 100px; overflow: scroll; overscroll-behavior: contain; } \
             .content { width: 400px; height: 400px; flex-shrink: 0; } \
             .none { overscroll-behavior: none; }",
        );
        let boundary_none = std::cell::Cell::new(false);
        let config = ui_core::Signal::new(elastic.signals(), Id::str("elastic-config"), || {
            ScrollConfig {
                edge_effect: Some(EdgeEffect::Elastic),
                ..Default::default()
            }
        });
        let elastic_view = || {
            let mut page = View::column()
                .class("page")
                .node_id(Id::str("page"))
                .scroll_config_signal(config.clone());
            if boundary_none.get() {
                page = page.class("none");
            }
            page.child(
                View::column()
                    .class("content")
                    .background(ui_core::Color::WHITE),
            )
            .into()
        };
        elastic.build((200, 100), 1.0, 30.0, 0.0, Some(pointer), |cx| {
            cx.set_scroll(Id::str("page"), 200.0, 300.0);
            elastic_view()
        });
        elastic.build((200, 100), 1.0, 30.0, 0.0, Some(pointer), |cx| {
            cx.set_scroll(Id::str("page"), 200.0, 300.0);
            elastic_view()
        });
        let finger = ScrollInput {
            source: ScrollSource::Finger,
            precision: ScrollPrecision::Precise,
            phase_x: ScrollPhase::Updated,
            phase_y: ScrollPhase::Updated,
            ..Default::default()
        };
        assert!(elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(60.0, 60.0),
                input: finger
            },
            31.0
        ));
        elastic.build((200, 100), 1.0, 31.0, 1.0, Some(pointer), |_| {
            elastic_view()
        });
        let key = Id::str("page");
        let root = elastic.reconciler.root().unwrap();
        let child = elastic.reconciler.node(root).unwrap().children[0];
        let visual = elastic.scrolls[&key].visual_offset();
        assert_eq!(
            elastic.scrolls[&key].offset,
            ui_core::cx::ScrollOffset { x: 200.0, y: 300.0 }
        );
        assert!(
            visual.x > 200.0 && visual.y > 300.0,
            "feedback is separate from the logical range"
        );
        assert!(
            elastic
                .reconciler
                .node(child)
                .unwrap()
                .visual_rect()
                .min_y()
                < -300.0,
            "layout preserves the feedback displacement"
        );
        assert!(
            !elastic.is_animating(),
            "the active finger holds its displacement"
        );
        elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::ZERO,
                input: ScrollInput {
                    phase_x: ScrollPhase::Ended,
                    phase_y: ScrollPhase::Unspecified,
                    ..finger
                },
            },
            31.0,
        );
        assert!(
            elastic.is_animating(),
            "axis stop starts the return without another wheel step"
        );
        elastic.build((200, 100), 1.0, 31.1, 0.1, Some(pointer), |_| {
            elastic_view()
        });
        let returning = elastic.scrolls[&key].visual_offset();
        assert!(returning.x > 200.0 && returning.x < visual.x);
        assert_eq!(
            returning.y, visual.y,
            "stopping x does not release the still-active y axis"
        );
        elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::ZERO,
                input: ScrollInput {
                    phase_x: ScrollPhase::Unspecified,
                    phase_y: ScrollPhase::Ended,
                    ..finger
                },
            },
            31.1,
        );
        elastic.build((200, 100), 1.0, 32.1, 1.0, Some(pointer), |_| {
            elastic_view()
        });
        assert_eq!(
            elastic.scrolls[&key].visual_offset(),
            elastic.scrolls[&key].offset
        );
        assert!(!elastic.is_animating());
        boundary_none.set(true);
        elastic.build((200, 100), 1.0, 33.0, 0.9, Some(pointer), |_| {
            elastic_view()
        });
        assert!(!elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(60.0, 60.0),
                input: finger
            },
            33.0
        ));
        assert_eq!(
            elastic.scrolls[&key].visual_offset(),
            elastic.scrolls[&key].offset,
            "none forbids local feedback, not merely chaining"
        );
        boundary_none.set(false);
        elastic.build((200, 100), 1.0, 34.0, 1.0, Some(pointer), |_| {
            elastic_view()
        });
        assert!(elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(60.0, 60.0),
                input: finger
            },
            34.0
        ));
        let stretched = elastic.scrolls[&key].visual_offset();
        assert!(elastic.handle_at(
            &ui_core::Event::Scroll {
                pos: pointer,
                delta: Point::new(-5.0, -5.0),
                input: finger
            },
            34.0
        ));
        assert_eq!(
            elastic.scrolls[&key].offset,
            ui_core::cx::ScrollOffset { x: 200.0, y: 300.0 },
            "reversing first spends the outstanding stretch, not the content range"
        );
        let unwinding = elastic.scrolls[&key].visual_offset();
        assert!(unwinding.x > 200.0 && unwinding.x < stretched.x);
        assert!(unwinding.y > 300.0 && unwinding.y < stretched.y);
        config.set(ScrollConfig {
            edge_effect: Some(EdgeEffect::None),
            ..Default::default()
        });
        elastic.build((200, 100), 1.0, 34.0, 0.0, Some(pointer), |_| {
            elastic_view()
        });
        assert_eq!(
            elastic.scrolls[&key].visual_offset(),
            elastic.scrolls[&key].offset,
            "a live policy change removes feedback immediately"
        );

        config.set(ScrollConfig {
            edge_effect: Some(EdgeEffect::Elastic),
            pan_buttons: Some(ui_core::input::scroll::PanButtons::PRIMARY),
            ..Default::default()
        });
        elastic.build((200, 100), 1.0, 35.0, 1.0, Some(pointer), |_| {
            elastic_view()
        });
        elastic
            .apply_scroll_options(
                root,
                ui_core::input::scroll::ScrollToOptions {
                    x: Some(0.0),
                    y: Some(0.0),
                    ..Default::default()
                },
                35.0,
            )
            .unwrap();
        elastic.build((200, 100), 1.0, 35.0, 0.0, Some(pointer), |_| {
            elastic_view()
        });
        assert_eq!(elastic.scrolls[&key].offset.y, 0.0);
        elastic.handle_at(
            &ui_core::Event::PointerPressed {
                pos: Point::new(50.0, 80.0),
                button: ui_core::PointerButton::Primary,
            },
            35.0,
        );
        elastic.handle_at(
            &ui_core::Event::PointerMoved {
                pos: Point::new(50.0, 20.0),
            },
            35.05,
        );
        elastic.handle_at(
            &ui_core::Event::PointerReleased {
                pos: Point::new(50.0, 20.0),
                button: ui_core::PointerButton::Primary,
            },
            35.06,
        );
        assert_eq!(elastic.scrolls[&key].offset.y, 60.0);
        assert_eq!(
            elastic.scrolls[&key].visual_offset(),
            elastic.scrolls[&key].offset,
            "the release is inside the range, not already stretched by the pointer"
        );
        elastic.build((200, 100), 1.0, 35.4, 0.34, Some(pointer), |_| {
            elastic_view()
        });
        assert_eq!(elastic.scrolls[&key].offset.y, 300.0);
        assert!(
            elastic.scrolls[&key].visual_offset().y > 300.0,
            "a released fling enters permitted elastic feedback at its boundary"
        );
        elastic.build((200, 100), 1.0, 36.4, 1.0, Some(pointer), |_| {
            elastic_view()
        });
        assert_eq!(elastic.scrolls[&key].visual_offset().y, 300.0);
        assert!(!elastic.is_animating());

        use ui_core::input::scroll::PanButtons;
        let mut pan_lane = self::lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .strip { width: 200px; height: 80px; overflow-x: scroll; overflow-y: hidden; flex-shrink: 0; } \
             .content { width: 400px; height: 80px; flex-shrink: 0; } \
             .spacer { width: 200px; height: 400px; flex-shrink: 0; }",
        );
        let config = ScrollConfig {
            pan_buttons: Some(PanButtons::PRIMARY),
            ..Default::default()
        };
        let pan_view = || {
            View::column()
                .class("page")
                .node_id(Id::str("page"))
                .scroll_config(config)
                .child(
                    View::column()
                        .class("strip")
                        .node_id(Id::str("strip"))
                        .scroll_config(config)
                        .child(View::column().class("content")),
                )
                .child(View::column().class("spacer"))
                .into()
        };
        pan_lane.build((200, 100), 1.0, 40.0, 0.0, Some(pointer), |_| pan_view());
        pan_lane.handle_at(
            &ui_core::Event::PointerPressed {
                pos: Point::new(80.0, 60.0),
                button: ui_core::PointerButton::Primary,
            },
            40.0,
        );
        pan_lane.handle_at(
            &ui_core::Event::PointerMoved {
                pos: Point::new(80.0, 10.0),
            },
            40.1,
        );
        assert_eq!(
            pan_lane.scrolls[&Id::str("strip")].offset.x,
            0.0,
            "pointer panning must not use wheel-only upright mapping"
        );
        assert_eq!(
            pan_lane.scrolls[&Id::str("page")].offset.y,
            50.0,
            "the independent vertical axis chains through a horizontal strip"
        );
        pan_lane.handle_at(
            &ui_core::Event::PointerMoved {
                pos: Point::new(30.0, 10.0),
            },
            40.2,
        );
        assert_eq!(pan_lane.scrolls[&Id::str("strip")].offset.x, 50.0);
        assert_eq!(pan_lane.scrolls[&Id::str("page")].offset.y, 50.0);
        pan_lane.set_blocked(true);
        assert!(
            pan_lane.pan.is_none(),
            "modal blocking releases the engine gesture"
        );
    }

    #[test]
    fn scroll_policy_respects_nearest_defaults_and_live_partial_overrides() {
        use ui_core::env::{Env, Props};
        use ui_core::input::scroll::{ScrollConfig, ScrollDefaults, WheelSmoothing};
        use ui_core::view::Provider;

        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 600px; }",
        );
        let config = ui_core::Signal::new(lane.signals(), Id::str("scroll-config"), || {
            ScrollConfig::default()
        });
        let defaults = ui_core::Signal::new(lane.signals(), Id::str("scroll-defaults"), || {
            ScrollDefaults {
                wheel_smoothing: WheelSmoothing::On,
                ..Default::default()
            }
        });
        let motion = ui_core::Signal::new(lane.signals(), Id::str("scroll-motion"), || {
            ui_core::view::MotionPreference::Full
        });
        let motion_provider = Provider::motion(motion.clone());
        let provider = |props| Provider::new(Env::with_props(None, (), props));
        let mut outer = Props::new();
        outer.set(defaults.clone());
        let outer = provider(outer).with_invalidates([defaults.id()]);
        let mut inner = Props::new();
        inner.set(ScrollDefaults {
            wheel_smoothing: WheelSmoothing::Off,
            ..Default::default()
        });
        let inner = provider(inner);
        let pointer = Point::new(50.0, 50.0);
        let view = |local: bool| -> View {
            let element = View::column()
                .class("page")
                .node_id(Id::str("page"))
                .sense(ui_core::Sense::SCROLL_OWNED)
                .scroll_config_signal(config.clone())
                .child(View::column().class("content"));
            let content: View = if local {
                View::provide(inner.clone(), element).into()
            } else {
                element.into()
            };
            View::provide(
                motion_provider.clone(),
                View::provide(outer.clone(), content),
            )
            .into()
        };
        lane.build((200, 100), 1.0, 0.0, 0.0, Some(pointer), |_| view(true));
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 1.0));
        assert!(
            !lane.is_animating(),
            "nearest fixed defaults shadow outer signals"
        );
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 40.0);

        config.set(ScrollConfig {
            wheel_smoothing: Some(WheelSmoothing::On),
            ..Default::default()
        });
        assert!(lane.has_pending_update());
        lane.build((200, 100), 1.0, 1.1, 0.1, Some(pointer), |_| view(true));
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 2.0));
        assert!(lane.is_animating(), "an explicit element field wins");
        lane.build((200, 100), 1.0, 2.1, 0.1, Some(pointer), |_| view(true));
        let sampled = lane.scrolls[&Id::str("page")].offset.y;
        config.set(ScrollConfig::default());
        lane.build((200, 100), 1.0, 2.1, 0.0, Some(pointer), |_| view(true));
        assert!(
            !lane.is_animating(),
            "disabling smoothing drops only the destination"
        );
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, sampled);

        lane.build((200, 100), 1.0, 3.0, 0.9, Some(pointer), |_| view(false));
        assert!(lane.handle_at(&ui_core::Event::wheel(pointer, 40.0), 3.0));
        assert!(
            lane.is_animating(),
            "removing local defaults restores outer policy"
        );
        defaults.set(ScrollDefaults {
            wheel_smoothing: WheelSmoothing::Off,
            ..Default::default()
        });
        assert!(lane.has_pending_update());
        lane.build((200, 100), 1.0, 3.0, 0.0, Some(pointer), |_| view(false));
        assert!(
            !lane.is_animating(),
            "a provider-only write cancels wheel motion"
        );

        lane.build((200, 100), 1.0, 4.0, 1.0, Some(pointer), |cx| {
            cx.scroll_to(Id::str("page"), 0.0, 300.0);
            view(false)
        });
        assert!(
            lane.is_animating(),
            "wheel policy does not disable programmatic motion"
        );
        motion.set(ui_core::view::MotionPreference::Reduced);
        lane.build((200, 100), 1.0, 4.0, 0.0, Some(pointer), |_| view(false));
        assert!(
            !lane.is_animating(),
            "subtree reduced motion settles a programmatic destination"
        );
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 300.0);
    }

    #[test]
    fn programmatic_scroll_requests_move_and_settle_the_scroller() {
        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 400px; flex-shrink: 0; } \
             .hidden { overflow: hidden; } .clipped { overflow: clip; } \
             .smooth { scroll-behavior: smooth; }",
        );
        let overflow = std::cell::Cell::new(0);
        let reference = ui_core::ElementRef::new();
        let result = Rc::new(RefCell::new(None::<ui_core::input::scroll::ScrollRequest>));
        let view = || {
            let mut page = View::column().fill().class("page");
            page = match overflow.get() {
                1 => page.class("hidden"),
                2 => page.class("clipped"),
                3 => page.class("smooth"),
                _ => page,
            };
            View::from(
                page.node_id(Id::str("page"))
                    .bind(&reference)
                    .on(ui_core::input::handlers::EventKind::Click, {
                        let reference = reference.clone();
                        let result = Rc::clone(&result);
                        move |event| {
                            drop(event.scroll_to(
                                &reference,
                                ui_core::input::scroll::ScrollToOptions {
                                    y: Some(80.0),
                                    behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                                    ..Default::default()
                                },
                            ));
                            *result.borrow_mut() = Some(event.scroll_to(
                                &reference,
                                ui_core::input::scroll::ScrollToOptions {
                                    x: Some(0.0),
                                    behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                                    ..Default::default()
                                },
                            ));
                        }
                    })
                    .child(View::column().class("content")),
            )
        };
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| view());
        let page = lane.reconciler.root().expect("root");
        let content = lane.reconciler.node(page).expect("page").children[0];
        let content_y = |lane: &TemplateFrame| {
            lane.reconciler
                .node(content)
                .expect("content")
                .visual_rect()
                .origin
                .y
        };

        lane.build((200, 100), 1.0, 0.1, 0.1, None, |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 80.0);
            view()
        });
        assert_eq!(content_y(&lane), -80.0);
        assert!(!lane.is_animating(), "a jump does not leave motion behind");

        lane.build((200, 100), 1.0, 0.2, 0.1, None, |cx| {
            cx.scroll_to(Id::str("page"), 0.0, 160.0);
            view()
        });
        assert_eq!(
            content_y(&lane),
            -80.0,
            "the smooth move starts where it was"
        );
        assert!(lane.is_animating(), "the smooth move owes frames");
        assert!(!lane.handle(&ui_core::Event::Scroll {
            pos: Point::new(50.0, 50.0),
            delta: Point::ZERO,
            input: ui_core::input::scroll::ScrollInput {
                source: ui_core::input::scroll::ScrollSource::Finger,
                precision: ui_core::input::scroll::ScrollPrecision::Precise,
                phase_y: ui_core::input::scroll::ScrollPhase::Ended,
                ..Default::default()
            },
        }));
        assert!(
            lane.is_animating(),
            "an axis stop is not a new wheel movement"
        );
        assert!(
            lane.next_wake().is_some(),
            "the loop must wake to advance it"
        );

        lane.build((200, 100), 1.0, 0.35, 0.15, None, |_| view());
        let mid = content_y(&lane);
        assert!(
            mid < -80.0 && mid > -160.0,
            "the move is still travelling: {mid}"
        );

        lane.build((200, 100), 1.0, 1.0, 0.65, None, |_| view());
        assert_eq!(content_y(&lane), -160.0);
        assert!(!lane.is_animating(), "a landed move releases the wake");

        lane.build((200, 100), 1.0, 1.5, 1.15, None, |cx| {
            cx.scroll_to(Id::str("page"), 0.0, 0.0);
            view()
        });
        assert!(lane.is_animating());
        assert!(lane.handle(&ui_core::Event::Scroll {
            pos: Point::new(50.0, 50.0),
            delta: Point::new(0.0, 60.0),
            input: Default::default(),
        }));
        lane.build((200, 100), 1.0, 1.6, 1.25, None, |_| view());
        assert_eq!(
            content_y(&lane),
            -220.0,
            "the wheel takes the scroller back from a smooth move"
        );
        assert!(!lane.is_animating(), "the cancelled move leaves no wake");

        overflow.set(1);
        lane.build((200, 100), 1.0, 2.0, 0.4, None, |cx| {
            cx.set_scroll(Id::str("page"), 80.0, 100.0);
            view()
        });
        assert_eq!(
            content_y(&lane),
            -100.0,
            "hidden allows programmatic scrolling"
        );
        assert_eq!(lane.scrolls[&Id::str("page")].offset.x, 0.0);
        assert!(!lane.handle_at(&ui_core::Event::wheel(Point::new(50.0, 50.0), 40.0), 2.0));
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 100.0);

        overflow.set(2);
        lane.build((200, 100), 1.0, 3.0, 1.0, None, |cx| {
            cx.scroll_to(Id::str("page"), 0.0, 200.0);
            cx.scroll_to(Id::str("missing"), 0.0, 200.0);
            view()
        });
        assert_eq!(content_y(&lane), 0.0, "clip disables all scroll mechanisms");
        assert!(
            lane.scrolls.is_empty(),
            "non-scroll targets retain no offset or activity"
        );
        assert!(!lane.is_animating());

        overflow.set(1);
        lane.build((200, 100), 1.0, 4.0, 1.0, None, |_| view());
        lane.apply_scroll_options(
            page,
            ui_core::input::scroll::ScrollToOptions {
                y: Some(180.0),
                behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                ..Default::default()
            },
            4.0,
        )
        .unwrap();
        lane.apply_scroll_options(
            page,
            ui_core::input::scroll::ScrollToOptions {
                x: Some(20.0),
                ..Default::default()
            },
            4.0,
        )
        .unwrap();
        assert_eq!(
            lane.scrolls[&Id::str("page")].offset,
            ui_core::cx::ScrollOffset { x: 0.0, y: 180.0 },
            "an omitted axis preserves the position from the preceding request"
        );

        overflow.set(3);
        lane.build((200, 100), 1.0, 5.0, 1.0, None, |_| view());
        lane.apply_scroll_options(
            page,
            ui_core::input::scroll::ScrollToOptions {
                y: Some(300.0),
                ..Default::default()
            },
            5.0,
        )
        .unwrap();
        let automatic_motion = lane.is_animating();
        lane.apply_scroll_options(
            page,
            ui_core::input::scroll::ScrollToOptions {
                x: Some(0.0),
                behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                ..Default::default()
            },
            5.1,
        )
        .unwrap();
        let sampled = lane.scrolls[&Id::str("page")].offset.y;
        let instant_motion = lane.is_animating();
        lane.apply_scroll_options(
            page,
            ui_core::input::scroll::ScrollToOptions {
                y: Some(f32::INFINITY),
                behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                ..Default::default()
            },
            5.1,
        )
        .unwrap();
        assert_eq!(
            (
                automatic_motion,
                sampled > 180.0 && sampled < 300.0,
                instant_motion,
                lane.scrolls[&Id::str("page")].offset.y,
            ),
            (true, true, false, 0.0),
            "Auto uses CSS, omitted axes sample motion ({sampled}), Instant cancels, non-finite normalizes"
        );

        lane.handle_at(
            &ui_core::Event::PointerPressed {
                pos: Point::new(50.0, 50.0),
                button: ui_core::PointerButton::Primary,
            },
            6.0,
        );
        lane.handle_at(
            &ui_core::Event::PointerReleased {
                pos: Point::new(50.0, 50.0),
                button: ui_core::PointerButton::Primary,
            },
            6.0,
        );
        assert!(
            result
                .borrow()
                .as_ref()
                .expect("submitted")
                .try_result()
                .is_none()
        );
        lane.build((200, 100), 1.0, 6.0, 1.0, None, |_| view());
        assert_eq!(
            (
                result.borrow().as_ref().unwrap().try_result(),
                content_y(&lane)
            ),
            (
                Some(Ok(ui_core::input::scroll::ScrollOutcome::Unchanged)),
                -80.0
            ),
            "FIFO submission commits before painting even when the first observer is dropped"
        );

        let mut mounted = self::lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 400px; flex-shrink: 0; }",
        );
        let visible = ui_core::Signal::new(mounted.signals(), Id::str("visible"), || false);
        let target = ui_core::ElementRef::new();
        let acceptance = Rc::new(RefCell::new(None::<ui_core::input::scroll::ScrollRequest>));
        let mount_view = || {
            let mut root = View::column()
                .fill()
                .on(ui_core::input::handlers::EventKind::Click, {
                    let visible = visible.clone();
                    let target = target.clone();
                    let acceptance = Rc::clone(&acceptance);
                    move |event| {
                        visible.set(true);
                        *acceptance.borrow_mut() = Some(event.scroll_to(
                            &target,
                            ui_core::input::scroll::ScrollToOptions {
                                y: Some(180.0),
                                behavior: ui_core::input::scroll::ScrollBehavior::Instant,
                                ..Default::default()
                            },
                        ));
                    }
                });
            if visible.get() {
                root = root.child(
                    View::column()
                        .class("page")
                        .bind(&target)
                        .child(View::column().class("content")),
                );
            }
            View::from(root)
        };
        mounted.build((200, 100), 1.0, 0.0, 0.0, None, |_| mount_view());
        assert_eq!(
            mounted.reconciler.resolve(&target),
            Err(ui_core::tree::reference::TargetError::Unbound)
        );
        for event in [
            ui_core::Event::PointerPressed {
                pos: Point::new(50.0, 50.0),
                button: ui_core::PointerButton::Primary,
            },
            ui_core::Event::PointerReleased {
                pos: Point::new(50.0, 50.0),
                button: ui_core::PointerButton::Primary,
            },
        ] {
            mounted.handle_at(&event, 1.0);
        }
        assert!(visible.peek());
        mounted.build((200, 100), 1.0, 1.0, 1.0, None, |_| mount_view());
        let scroller = mounted.reconciler.resolve(&target).unwrap();
        let child = mounted.reconciler.node(scroller).unwrap().children[0];
        assert_eq!(
            (
                acceptance.borrow().as_ref().unwrap().try_result(),
                mounted
                    .reconciler
                    .node(child)
                    .unwrap()
                    .visual_rect()
                    .origin
                    .y,
                mounted.reconciler.has_scroll_operations(),
            ),
            (
                Some(Ok(ui_core::input::scroll::ScrollOutcome::Applied)),
                -180.0,
                false,
            ),
            "a signal-mounted target uses its first real extent before paint"
        );
    }

    #[test]
    fn builds_read_scroll_geometry_and_fold_their_own_jump() {
        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 400px; }",
        );
        let seen: Rc<RefCell<Vec<Option<ui_core::cx::ScrollGeom>>>> =
            Rc::new(RefCell::new(Vec::new()));
        let view = || {
            View::from(
                View::column()
                    .fill()
                    .class("page")
                    .node_id(Id::str("page"))
                    .child(View::column().class("content")),
            )
        };
        let record = |cx: &mut ui_core::Cx<'_>| {
            seen.borrow_mut().push(cx.scroll_of(Id::str("page")));
        };

        lane.build((200, 100), 1.0, 0.0, 0.0, None, |cx| {
            record(cx);
            view()
        });
        assert!(
            seen.borrow()[0].is_none(),
            "no layout exists before the first build"
        );

        lane.build((200, 100), 1.0, 0.1, 0.1, None, |cx| {
            record(cx);
            view()
        });
        let geometry = seen.borrow()[1].expect("the committed layout's geometry");
        assert_eq!((geometry.extent_h, geometry.viewport_h), (400.0, 100.0));
        assert_eq!(geometry.offset_y, 0.0);
        assert!(!geometry.active);

        lane.build((200, 100), 1.0, 0.2, 0.2, None, |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 80.0);
            record(cx);
            view()
        });
        assert_eq!(
            seen.borrow()[2].expect("geometry").offset_y,
            80.0,
            "a build's own jump is folded into what it reads"
        );

        assert!(lane.handle(&ui_core::Event::Scroll {
            pos: Point::new(50.0, 50.0),
            delta: Point::new(0.0, 20.0),
            input: Default::default(),
        }));
        lane.build((200, 100), 1.0, 0.3, 0.3, None, |cx| {
            record(cx);
            view()
        });
        let geometry = seen.borrow()[3].expect("geometry");
        assert!(geometry.active, "the wheel is visible to the next build");
        assert_eq!(geometry.offset_y, 100.0);

        lane.build((200, 100), 1.0, 0.4, 0.4, None, |cx| {
            record(cx);
            view()
        });
        assert!(
            !seen.borrow()[4].expect("geometry").active,
            "wheel activity lasts one build"
        );
    }

    #[test]
    fn clean_geometry_refresh_waits_for_new_placement_demand() {
        use ui_core::Rect;
        use ui_core::layout::engine::LayoutStore;

        let mut frame = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .content { height: 400px; }",
        );
        let view = || {
            View::from(
                View::column()
                    .fill()
                    .class("page")
                    .node_id(Id::str("page"))
                    .child(View::column().class("content").node_id(Id::str("content"))),
            )
        };
        frame.build((200, 100), 1.0, 0.0, 0.0, None, |_| view());
        let root = frame.reconciler.root().unwrap();
        let content =
            LayoutStore::find_by_id(&frame.reconciler, Id::str("content")).expect("content node");
        let viewport = Rect::new(0.0, 0.0, 200.0, 100.0);
        assert!(!frame.engine.has_geometry_demand());

        LayoutStore::set_scroll(&mut frame.reconciler, root, Point::new(0.0, 80.0));
        frame.refresh_geometry(root, viewport);
        assert_eq!(
            LayoutStore::geometry(&frame.reconciler, content)
                .expect("content geometry")
                .rect
                .origin
                .y,
            0.0,
            "a clean refresh must not traverse geometry again"
        );

        frame.engine.open_geometry_demand();
        frame.refresh_geometry(root, viewport);
        assert_eq!(
            LayoutStore::geometry(&frame.reconciler, content)
                .expect("content geometry")
                .rect
                .origin
                .y,
            -80.0
        );
        assert!(!frame.engine.has_geometry_demand());
    }

    #[test]
    fn an_event_handler_can_focus_a_bound_element() {
        use ui_core::{ElementRef, Event, EventKind, PointerButton};

        let mut lane = lane("");
        let trigger = ElementRef::new();
        let target = ElementRef::new();
        let page = || {
            let target_for_click = target.clone();
            View::column()
                .fill()
                .child(
                    View::button("focus")
                        .bind(&trigger)
                        .width(80.0)
                        .height(30.0)
                        .on(EventKind::Click, move |ctx| {
                            ctx.focus(&target_for_click);
                        }),
                )
                .child(
                    View::column()
                        .bind(&target)
                        .sense(ui_core::Sense::FOCUSABLE)
                        .width(120.0)
                        .height(30.0),
                )
        };
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| page().into());
        let trigger_node = lane.reconciler.resolve(&trigger).expect("trigger mounted");
        let target_node = lane.reconciler.resolve(&target).expect("target mounted");
        let rect = lane
            .reconciler
            .node(trigger_node)
            .expect("trigger runtime")
            .visual_rect();
        let at = Point::new(rect.origin.x + 4.0, rect.origin.y + 4.0);
        lane.handle(&Event::PointerPressed {
            pos: at,
            button: PointerButton::Primary,
        });
        lane.handle(&Event::PointerReleased {
            pos: at,
            button: PointerButton::Primary,
        });
        assert_ne!(
            lane.router.focused(),
            Some(target_node),
            "focus waits for the declaration and layout that follow the handler"
        );

        lane.build((200, 100), 1.0, 0.1, 0.1, None, |_| page().into());
        assert_eq!(
            lane.router.focused(),
            Some(target_node),
            "the handler's element reference became the live focus target"
        );
    }

    #[test]
    fn an_event_handler_can_write_the_clipboard() {
        use ui_core::{ElementRef, Event, EventKind, PointerButton};

        let mut lane = lane("");
        let trigger = ElementRef::new();
        let page = || {
            View::button("copy")
                .bind(&trigger)
                .width(80.0)
                .height(30.0)
                .on(EventKind::Click, |ctx| ctx.copy_text("hello"))
        };
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| page().into());
        let trigger_node = lane.reconciler.resolve(&trigger).expect("trigger mounted");
        let rect = lane
            .reconciler
            .node(trigger_node)
            .expect("trigger runtime")
            .visual_rect();
        let at = Point::new(rect.origin.x + 4.0, rect.origin.y + 4.0);
        lane.handle(&Event::PointerPressed {
            pos: at,
            button: PointerButton::Primary,
        });
        lane.handle(&Event::PointerReleased {
            pos: at,
            button: PointerButton::Primary,
        });

        let copies = lane.take_copies();
        assert_eq!(copies.len(), 1);
        assert!(matches!(
            &copies[0],
            crate::clipboard::ClipboardCommand::Copy {
                content: crate::clipboard::ClipboardContent::Text(text),
                kind: crate::clipboard::ClipboardKind::Selection,
            } if text == "hello"
        ));
    }

    #[test]
    fn programmatic_reveal_and_focus_use_the_live_tree() {
        let mut lane = lane(
            ".page { width: 200px; height: 100px; overflow-y: scroll; } \
             .row { width: 200px; height: 100px; flex-shrink: 0; } \
             .hidden { overflow: hidden; } \
             .smooth { --behavior: smooth; scroll-behavior: var(--behavior); }",
        );
        let hidden = std::cell::Cell::new(false);
        let smooth = std::cell::Cell::new(false);
        let view = |with_first: bool| {
            let mut page = View::column().fill().class("page").node_id(Id::str("page"));
            if hidden.get() {
                page = page.class("hidden");
            }
            if smooth.get() {
                page = page.class("smooth");
            }
            for index in 0..4 {
                let mut row = View::column().class("row").key(Id::of(("row", index)));
                if index == 0 {
                    if !with_first {
                        continue;
                    }
                    row = row
                        .node_id(Id::str("first"))
                        .sense(ui_core::Sense::FOCUSABLE)
                        .background(ui_core::Color::rgb(1.0, 0.0, 0.0));
                }
                if index == 3 {
                    row = row
                        .node_id(Id::str("target"))
                        .sense(ui_core::Sense::FOCUSABLE)
                        .background(ui_core::Color::rgb(0.0, 0.0, 1.0));
                }
                page = page.child(row);
            }
            View::from(page)
        };
        lane.build((200, 100), 1.0, 0.0, 0.0, None, |_| view(true));
        let page = lane.reconciler.root().expect("root");
        let first = lane.reconciler.node(page).expect("page").children[0];
        let target = lane.reconciler.node(page).expect("page").children[3];
        assert_eq!(
            lane.reconciler
                .node(target)
                .expect("target")
                .visual_rect()
                .origin
                .y,
            300.0
        );

        lane.build((200, 100), 1.0, 0.1, 0.1, None, |cx| {
            cx.bring_into_view(Id::str("target"));
            cx.request_focus(Id::str("first"));
            view(true)
        });
        assert_eq!(lane.router.focused(), Some(first));
        assert!(lane.router.focus_visible());
        assert!(
            lane.has_pending_update(),
            "reveal and focus owe the next frame"
        );

        lane.build((200, 100), 1.0, 0.2, 0.2, None, |_| view(true));
        assert_eq!(
            lane.reconciler
                .node(target)
                .expect("target")
                .visual_rect()
                .origin
                .y,
            0.0,
            "the reveal moved the scroller the least amount that shows the target"
        );

        lane.build((200, 100), 1.0, 0.3, 0.3, None, |_| view(false));
        assert!(
            lane.router.focused().is_none(),
            "removing the focused row drops focus"
        );

        hidden.set(true);
        lane.build((200, 100), 1.0, 1.0, 0.7, None, |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 0.0);
            view(true)
        });
        lane.build((200, 100), 1.0, 1.1, 0.1, None, |cx| {
            cx.request_focus(Id::str("target"));
            view(true)
        });
        assert_eq!(
            lane.router.focused(),
            Some(target),
            "a hidden-overflow descendant remains focusable before it is revealed"
        );
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 300.0);

        lane.build((200, 100), 1.0, 1.2, 0.1, None, |_| view(true));
        smooth.set(true);
        lane.build((200, 100), 1.0, 2.0, 0.9, None, |cx| {
            cx.set_scroll(Id::str("page"), 0.0, 0.0);
            view(true)
        });
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 0.0);
        assert_eq!(
            lane.reconciler.node(page).expect("page").scroll_behavior(),
            ui_core::input::scroll::ScrollBehavior::Smooth
        );
        lane.build((200, 100), 1.0, 2.1, 0.1, None, |cx| {
            cx.bring_into_view(Id::str("target"));
            view(true)
        });
        assert_eq!(
            lane.scrolls[&Id::str("page")].offset.y,
            0.0,
            "automatic reveal starts from its displayed position"
        );
        assert!(lane.is_animating());
        for now in [2.2, 2.3, 2.4] {
            lane.build((200, 100), 1.0, now, 0.1, None, |cx| {
                cx.bring_into_view(Id::str("target"));
                view(true)
            });
            if now < 2.4 {
                let offset = lane.scrolls[&Id::str("page")].offset.y;
                assert!(offset > 0.0 && offset < 300.0);
            }
        }
        assert_eq!(lane.scrolls[&Id::str("page")].offset.y, 300.0);
        assert!(
            !lane.is_animating(),
            "repeated reveal must not restart motion"
        );
        let offscreen = ui_core::ElementRef::new();
        lane.routing_changed = false;
        lane.build((200, 100), 1.0, 3.0, 0.6, None, |_| {
            ui_core::div()
                .fill()
                .class("page")
                .key("scope-reveal-page")
                .node_id(Id::str("scope-reveal-page"))
                .child(ui_core::div().class("row"))
                .child(ui_core::div().class("row"))
                .child(ui_core::div().class("row"))
                .child(
                    ui_core::FocusScope::new().initial_focus(&offscreen).child(
                        ui_core::div()
                            .class("row")
                            .bind(&offscreen)
                            .focusability(ui_core::Focusability::Programmatic),
                    ),
                )
                .into()
        });
        assert_eq!(
            lane.router.focused(),
            Some(lane.reconciler.resolve(&offscreen).unwrap())
        );
        assert_eq!(
            lane.scrolls[&Id::str("scope-reveal-page")].offset.y,
            300.0,
            "automatic entry uses the same offscreen reveal path as explicit focus"
        );
    }

    #[test]
    fn embedded_clipboard_reads_do_not_reach_a_replaced_target() {
        use ui_core::input::embedded::{EmbeddedEvent, EmbeddedInput, EmbeddedTarget};

        #[derive(Default)]
        struct Probe {
            paste_requested: std::cell::Cell<bool>,
            pastes: RefCell<Vec<String>>,
        }

        impl EmbeddedInput for Probe {
            fn input(&self, input: EmbeddedEvent<'_>) -> bool {
                if input.modifiers.ctrl
                    && matches!(
                        input.event,
                        ui_core::Event::KeyPressed {
                            key: ui_core::Key::Char('v' | 'V')
                        }
                    )
                {
                    self.paste_requested.set(true);
                }
                true
            }

            fn focus(&self, _: bool) {}

            fn viewport(&self, _: ui_core::Rect, _: f32, _: bool) {}

            fn take_paste_request(&self) -> bool {
                self.paste_requested.replace(false)
            }

            fn paste(&self, text: String) -> bool {
                self.pastes.borrow_mut().push(text);
                true
            }
        }

        let first = Rc::new(Probe::default());
        let second = Rc::new(Probe::default());
        let second_target = std::cell::Cell::new(false);
        let mut frame = lane("");
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((160, 80), 1.0, time, 0.0, None, |cx| {
                cx.request_focus(Id::str("webview-probe"));
                let target = if second_target.get() {
                    Rc::clone(&second)
                } else {
                    Rc::clone(&first)
                };
                ui_core::div()
                    .node_id(Id::str("webview-probe"))
                    .width(100.0)
                    .height(50.0)
                    .focusability(ui_core::Focusability::Sequential)
                    .embedded_input(EmbeddedTarget(target))
                    .into()
            });
        };
        let request_paste = |frame: &mut TemplateFrame| {
            frame.handle(&ui_core::Event::Modifiers(ui_core::Modifiers {
                ctrl: true,
                ..Default::default()
            }));
            assert!(frame.handle(&ui_core::Event::KeyPressed {
                key: ui_core::Key::Char('v'),
            }));
            match frame.take_copies().as_slice() {
                [crate::clipboard::ClipboardCommand::ReadText { request }] => *request,
                commands => panic!("unexpected embedded clipboard commands: {commands:?}"),
            }
        };

        build(&mut frame, 0.0);
        let request = request_paste(&mut frame);
        assert!(frame.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("first".into())),
        }));
        assert_eq!(&*first.pastes.borrow(), &["first"]);

        first.pastes.borrow_mut().clear();
        let request = request_paste(&mut frame);
        second_target.set(true);
        frame.invalidate_build();
        build(&mut frame, 0.1);
        assert!(frame.handle(&ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("stale".into())),
        }));
        assert!(first.pastes.borrow().is_empty());
        assert!(second.pastes.borrow().is_empty());
    }
}
