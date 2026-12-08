//! The picker's `View` tree.
//!
//! The model, the services and the change table stay in `PickerState`; this module owns
//! only presentation and the translation from node events back into that table.

mod browse;
mod chrome;
mod controls;
mod dialogs;
mod menus;
mod prelude;
mod shared;

use browse::*;
use chrome::*;
use controls::*;
use dialogs::*;
use menus::*;
use prelude::*;
use shared::*;

const ROOT: &str = "picker/root";
const TOOLBAR: &str = "picker/toolbar";
const BODY: &str = "picker/body";
const PANEL: &str = "picker/panel";
const HEADER: &str = "picker/header";
const FOOTER: &str = "picker/footer";
const STATE: &str = "picker/state";

const ROW_HEIGHT: f32 = crate::metrics::ROW_HEIGHT;
const TOOLBAR_HEIGHT: f32 = 46.0;
const FOOTER_HEIGHT: f32 = 60.0;
const HEADER_HEIGHT: f32 = 28.0;
const CHOICES_HEIGHT: f32 = 44.0;
const PADDING: f32 = 12.0;
const GAP: f32 = 8.0;
const RULE: f32 = 1.0;
const SIDEBAR_WIDTH: f32 = 180.0;
const SIDEBAR_MIN_WIDTH: f32 = 720.0;
const MARK_SIZE: f32 = 20.0;
const COLUMN_INSET: f32 = 8.0;
const NAME_MIN_COLUMN: f32 = 60.0;
const SIZE_COLUMN: f32 = 84.0;
const MODIFIED_COLUMN: f32 = 150.0;
const GRID_IMAGE: f32 = 80.0;
const GRID_CELL_WIDTH: f32 = 116.0;
const GRID_CELL_HEIGHT: f32 = 136.0;
const GRID_GAP: f32 = 8.0;
const GRID_ROW_PITCH: f32 = GRID_CELL_HEIGHT + GRID_GAP;
const CRUMB_HEIGHT: f32 = 24.0;
const CRUMB_INSET: f32 = 2.0;
const CRUMB_ARROW: f32 = 20.0;
const ARROW_SIZE: f32 = 14.0;
const ICON_BUTTON: f32 = 34.0;
const GRID_PADDING: f32 = 6.0;
/// The band above the footer that names the files a job or a save touches: a card's
/// height, the gap between cards, the band's own inset, and how many cards it shows
/// before the list scrolls inside it.
const JOB_CARD_HEIGHT: f32 = 28.0;
const JOB_CARD_GAP: f32 = 4.0;
const JOB_BAND_PADDING: f32 = 8.0;
const JOB_VISIBLE_CARDS: usize = 4;
/// One card's pitch, which the band's row window steps by.
const JOB_CARD_PITCH: f32 = JOB_CARD_HEIGHT + JOB_CARD_GAP;
/// A card's own inset for its path.
const JOB_CARD_INSET: f32 = 10.0;
/// One menu level's minimum width.
const MENU_WIDTH: f32 = 252.0;
const POPUP_VIEWPORT_MARGIN: f32 = 12.0;
/// Space a dialog's title, actions and padding need around a scrolling body.
const MODAL_NON_SCROLL_HEIGHT: f32 = 120.0;
/// How long the pointer must rest on a cut name before its tooltip appears, in seconds.
const NAME_TOOLTIP_DELAY: f32 = 0.6;
const NAME_TOOLTIP_GAP: f32 = 4.0;
const NAME_TOOLTIP_WIDTH: f32 = 360.0;

fn filter_anchor_id() -> Id {
    Id::str("picker/filter-anchor")
}

fn choice_anchor_id(index: usize) -> Id {
    Id::of(("picker/choice-anchor", index))
}

fn crumb_anchor_id(path: &Path) -> Id {
    Id::of(("picker/crumb-anchor", path))
}

/// The owner of one picker's view lifetime.
///
/// The dialog callback is held here rather than in the component value: the view can be
/// cloned by the runtime, but the answer must be delivered exactly once when the last
/// handle goes away.
pub(crate) struct Runtime {
    pub(crate) state: RefCell<PickerState>,
    styles: ui_core::view::Provider,
    crumb_items: RefCell<Option<menus::CrumbMenuSnapshot>>,
    on_done: RefCell<Option<Box<dyn FnOnce(PickerOutcome)>>>,
    closing: Cell<bool>,
    started: Cell<bool>,
    /// The effect the last in-app drop reported, read by the drag source afterwards.
    last_drop: Cell<Option<(DropEffect, ui_core::Performer)>>,
}

impl Runtime {
    pub(crate) fn new(state: PickerState, on_done: Box<dyn FnOnce(PickerOutcome)>) -> Rc<Self> {
        Rc::new(Self {
            state: RefCell::new(state),
            styles: crate::style::provider(),
            crumb_items: RefCell::default(),
            on_done: RefCell::new(Some(on_done)),
            closing: Cell::new(false),
            started: Cell::new(false),
            last_drop: Cell::new(None),
        })
    }

    pub(crate) fn closing(&self) -> bool {
        self.closing.get()
    }

    pub(crate) fn mark_started(&self) {
        self.started.set(true);
    }

    pub(crate) fn finish(&self, outcome: PickerOutcome) {
        if self.closing.replace(true) {
            return;
        }
        if let Some(done) = self.on_done.borrow_mut().take() {
            done(outcome);
        }
    }

    fn take_drop(&self) -> Option<(DropEffect, ui_core::Performer)> {
        self.last_drop.take()
    }

    fn note_drop(&self, effect: DropEffect, performer: ui_core::Performer) {
        self.last_drop.set(Some((effect, performer)));
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if !self.started.get() || self.closing.get() {
            return;
        }
        if let Some(done) = self.on_done.borrow_mut().take() {
            done(PickerOutcome::Cancelled);
        }
    }
}

/// Build the view tree and keep the dialog's polling loop alive.
pub(crate) fn build(runtime: &Rc<Runtime>, cx: &mut Cx<'_>) -> View {
    let revision: Signal<u64> = cx.use_signal(Id::str("picker/revision"), || 0);
    let _ = revision.get();
    if runtime.closing() {
        cx.close_window();
    }
    runtime.mark_started();
    let width = cx.width() as f32;
    let height = cx.height() as f32;
    let modifiers = cx.modifiers();
    let context = Context {
        runtime: Rc::clone(runtime),
        revision,
        modifiers,
        width,
        height,
    };

    let mut state = runtime.state.borrow_mut();
    state.prepare(cx);
    if std::mem::take(&mut state.new_folder) {
        let name = cx.tr("picker-new-folder-name").to_string();
        state.create_folder(&name);
    }
    if let Some((at, target)) = state.context_menu.take()
        && !state.begin_menu_read(cx, at, target.clone())
    {
        open_context_menu(&mut state, at, target);
    }
    match state.poll_menu_read(cx) {
        Some(crate::MenuReadStep::Open { at, target }) => {
            open_context_menu(&mut state, at, target);
        }
        Some(crate::MenuReadStep::Refresh) => state.dirty = true,
        None => {}
    }
    state.poll_shell_invocations(cx);
    let tree = shell(&context, &mut state, cx);
    state.model.track_listing_dependencies(cx);
    let pending = state.take_outcome();
    drop(state);
    if let Some(outcome) = pending {
        runtime.finish(outcome);
    }
    tree
}

struct Context {
    runtime: Rc<Runtime>,
    revision: Signal<u64>,
    modifiers: Modifiers,
    width: f32,
    height: f32,
}

fn menu_available_height(context: &Context) -> f32 {
    (context.height - 2.0 * POPUP_VIEWPORT_MARGIN).max(1.0)
}

fn dialog_scroll_available_height(context: &Context) -> f32 {
    (context.height - 2.0 * POPUP_VIEWPORT_MARGIN - MODAL_NON_SCROLL_HEIGHT).max(1.0)
}

fn shell(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let pack = state.pack;
    state.name_tooltip = None;
    state.name_tooltip_candidate = None;
    let width = context.width.max(360.0);
    let height = context.height.max(240.0);
    let sidebar_width = if state.places.is_empty() || width < SIDEBAR_MIN_WIDTH {
        0.0
    } else {
        SIDEBAR_WIDTH
    };
    // The caller's controls unfold upward from the footer; the band's height is the
    // animation's value, so the body gives back exactly what the band takes as it grows.
    let choices = !state.choices.is_empty();
    let unfold = if choices {
        let spec = pack.motion.get(MotionName::Standard).spec;
        cx.animate(
            Id::str("picker/choices").with("open"),
            if state.options_open { 1.0 } else { 0.0 },
            spec,
        )
    } else {
        0.0
    };
    let band_height = CHOICES_HEIGHT * unfold;
    // The files a running job or a SaveFiles request names, listed above the footer. It is
    // there for as long as that set is, so it takes its own height out of the body.
    let (job_paths, job_current) = job_items(state);
    let job_height = job_band_height(job_paths.len());
    let body_height =
        (height - TOOLBAR_HEIGHT - FOOTER_HEIGHT - 2.0 * RULE - band_height - job_height).max(0.0);
    let mut children = vec![
        toolbar(context, state, cx, width),
        rule(width),
        body(context, state, cx, width, sidebar_width, body_height),
        rule(width),
    ];
    // Declared even at rest height zero so the band's scroller keeps its offset across a
    // close and the controls keep their ids; the clip is what hides them until it opens.
    if choices {
        children.push(choices_band(context, state, cx, width, band_height));
    }
    if job_height > 0.0 {
        children.push(job_band(
            state,
            cx,
            &job_paths,
            job_current.as_deref(),
            width,
            job_height,
        ));
    }
    children.push(footer(context, state, cx, width));
    if state.name_tooltip_dismissed != state.name_tooltip_candidate {
        state.name_tooltip_dismissed = None;
    }
    if let Some((anchor, name, description)) = state.name_tooltip.clone() {
        children.push(name_tooltip_panel(context, anchor, name, description));
    }
    children.extend(overlays(context, state, cx));
    let mut root = View::column()
        .node_id(Id::str(ROOT))
        .class(crate::style::ROOT)
        .class(ui_widgets::control::style::ROOT_CLASS)
        .relative()
        .width(width)
        .height(height)
        .children(children);
    for (chord, id) in PickerState::shortcuts() {
        root = root.window_shortcut(chord, id);
    }
    let keyboard = context.clone_handle();
    root = root.on(EventKind::Shortcut, move |event| {
        if let Some(id) = event.shortcut {
            keyboard.shortcut(id, event.modifiers);
        }
    });
    View::provide(context.runtime.styles.clone(), root).into()
}

fn rule(width: f32) -> View {
    View::column()
        .class(crate::style::RULE)
        .width(width)
        .height(RULE)
        .into()
}

impl Context {
    fn clone_handle(&self) -> ContextHandle {
        ContextHandle {
            runtime: Rc::clone(&self.runtime),
            revision: self.revision.clone(),
        }
    }
}

#[derive(Clone)]
struct ContextHandle {
    runtime: Rc<Runtime>,
    revision: Signal<u64>,
}

impl ContextHandle {
    fn bump(&self) {
        self.revision.update(|value| *value = value.wrapping_add(1));
    }

    fn activate(&self, id: Id) {
        let outcome = self
            .runtime
            .state
            .borrow_mut()
            .changed(id, Change::Activated);
        self.bump();
        if let Some(outcome) = outcome {
            self.runtime.finish(outcome);
        }
    }

    fn set_show_hidden(&self, request: ValueRequest<bool>) {
        let mut state = self.runtime.state.borrow_mut();
        if state.model.show_hidden() == request.before {
            state.set_show_hidden(request.proposed);
        }
        drop(state);
        self.bump();
    }

    fn set_conflict_apply_all(&self, identity: &Rc<()>, request: ValueRequest<CheckState>) {
        self.runtime.state.borrow_mut().set_conflict_apply_all(
            identity,
            request.before == CheckState::Checked,
            request.proposed == CheckState::Checked,
        );
        self.bump();
    }

    fn set_boolean_choice(
        &self,
        index: usize,
        basis: &ui_platform::chooser::ChooserChoice,
        request: ValueRequest<CheckState>,
    ) {
        self.runtime.state.borrow_mut().set_boolean_choice(
            index,
            basis,
            request.before == CheckState::Checked,
            request.proposed == CheckState::Checked,
        );
        self.bump();
    }

    fn dismiss(&self, id: Id) {
        let _ = self
            .runtime
            .state
            .borrow_mut()
            .changed(id, Change::Dismissed);
        self.bump();
    }

    fn close_menu(&self, owner: Id) {
        let _ = self
            .runtime
            .state
            .borrow_mut()
            .changed(owner, Change::MenuClosed);
        self.bump();
    }

    fn activate_menu(&self, owner: Id, item: Id) {
        let outcome = self
            .runtime
            .state
            .borrow_mut()
            .changed(owner, Change::MenuItem(item));
        let _ = self
            .runtime
            .state
            .borrow_mut()
            .changed(owner, Change::MenuClosed);
        self.bump();
        if let Some(outcome) = outcome {
            self.runtime.finish(outcome);
        }
    }

    fn shortcut(&self, id: ShortcutId, modifiers: Modifiers) {
        let outcome = self.runtime.state.borrow_mut().shortcut(id, modifiers);
        self.bump();
        if let Some(outcome) = outcome {
            self.runtime.finish(outcome);
        }
    }
}
