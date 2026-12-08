//! One engine-owned session: window, presenter, driver and teardown order.

use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ui_core::foundation::geom::Point;
#[cfg(feature = "gpu")]
use ui_core::timed;
use ui_platform::chooser::{
    ChooserAnswer, ChooserCapabilities, ChooserError, ChooserId, ChooserRequest,
};
use ui_platform::clipboard::ClipboardCopy;
use ui_platform::driver::{Driver, Turn};
use ui_platform::host::{Engine, PresentationOptions, SurfaceHandle, SurfaceStep};
#[cfg(feature = "gpu")]
use ui_platform::present::{PresentStats, SceneTarget};
use ui_platform::session::{HostSession, SessionOptions, Tick};
#[cfg(feature = "gpu")]
use ui_platform::text_pass::TextPass;
use ui_platform::view::{App, AppLoop};
use ui_platform::window::SurfaceSpec;

#[cfg(feature = "gpu")]
use crate::gpu_window::{GpuWindow, GpuWindowConfig};
use crate::window::WaylandWindow;
#[cfg(feature = "gpu")]
use ui_platform::window::{PopupSpec, SurfaceRole};

/// The GPU presenter as the engine's scene target.
#[cfg(feature = "gpu")]
struct GpuTarget<'a> {
    win: &'a mut WaylandWindow,
    gpu: &'a mut GpuWindow,
}

#[cfg(feature = "gpu")]
impl SceneTarget for GpuTarget<'_> {
    fn acquire_frame(&mut self) -> Option<ui_platform::present::FramePermit> {
        self.win.acquire_frame()
    }
    fn size(&self) -> (u32, u32) {
        let (w, h) = self.win.logical_size();
        let s = self.win.scale().max(f32::EPSILON);
        ((w as f32 * s).round() as u32, (h as f32 * s).round() as u32)
    }

    fn present_scene(
        &mut self,
        scene: &ui_core::render::draw::DrawList,
        text: &TextPass,
        damage: &ui_core::Damage,
        canvases: &[ui_platform::present::CanvasFrame],
    ) -> Result<PresentStats, String> {
        timed!(
            "atlas",
            self.gpu
                .sync_atlas(text)
                .map_err(|e| format!("atlas upload failed: {e}"))
        )?;
        let (w, h) = self.win.logical_size();
        // A changed canvas carries its list; an unchanged one only names the target the
        // renderer already holds.
        let uploads: Vec<ui_paint_gpu::CanvasUpload<'_>> = canvases
            .iter()
            .map(|canvas| ui_paint_gpu::CanvasUpload {
                id: canvas.id,
                size: canvas.size,
                list: canvas.changed.then_some(&canvas.list),
            })
            .collect();
        let out = self
            .gpu
            .present(self.win, (w, h), scene, damage, &uploads)
            .map_err(|e| format!("present failed: {e}"))?;
        Ok(PresentStats {
            draw_calls: out.draw_calls,
            band: out.band,
        })
    }

    fn set_cursor(&mut self, shape: ui_core::CursorShape) {
        self.win.set_cursor(ui_core::CursorIcon::Shape(shape));
    }
    fn set_cursor_icon(&mut self, cursor: ui_core::CursorIcon) {
        self.win.set_cursor(cursor);
    }

    fn set_input_region(&mut self, areas: &[ui_core::foundation::geom::Rect]) {
        self.win.set_input_areas(areas);
    }

    fn set_pointer_inside(&mut self, inside: bool) {
        self.win.apply_pointer_inside(inside);
    }

    fn set_ime(&mut self, state: ui_platform::present::ImeState) {
        self.win.set_ime(state);
    }

    fn commit_pending(&self) -> bool {
        self.win.ime_pending() || self.win.input_pending()
    }
}

/// One Wayland surface as a presenter: window, renderer, driver and its own input.
///
/// Dropped in declaration order, which is the order teardown needs: GPU objects while the
/// surface still exists, then the driver, then the window.
pub struct Presenter {
    #[cfg(feature = "gpu")]
    gpu: Option<GpuWindow>,
    driver: Driver,
    /// What this surface was opened as, so a panel it opens is named the same way.
    #[cfg(feature = "gpu")]
    spec: SurfaceSpec,
    win: WaylandWindow,
    /// Scripted pointer for the next frame; see `set_pointer`.
    pointer: Option<Point>,
    /// The backend's eventfd: a portal answer arrives on a D-Bus reader thread, which the
    /// compositor connection knows nothing about, so the thread bumps this to end the wait.
    wake: Option<Arc<OwnedFd>>,
    /// This surface's portal file chooser, connected on first use.
    chooser: std::cell::RefCell<crate::chooser::PortalChooser>,
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.win.release_dialog();
    }
}

/// An app and the one surface it drives, for code that runs a single window itself.
///
/// The loop is dropped before the presenter, so the engine lets go of the window it built
/// frames for rather than the other way round.
pub struct Session<A: App> {
    lp: AppLoop<A>,
    presenter: Presenter,
}

impl Presenter {
    /// Open the surface and pick a presenter.
    pub fn open(opts: SessionOptions) -> Result<Self, String> {
        Self::open_linked(opts, None)
    }

    /// Open on an existing connection, so this surface is one of several.
    pub fn open_on(link: &crate::link::WaylandLink, opts: SessionOptions) -> Result<Self, String> {
        Self::open_linked(opts, Some(link))
    }

    fn open_linked(
        opts: SessionOptions,
        link: Option<&crate::link::WaylandLink>,
    ) -> Result<Self, String> {
        let spec = opts.surface.clone();
        let uncapped = opts.uncapped;
        let want_gpu = !opts.cpu_presenter;
        let win = match link {
            Some(link) => link.surface(opts.surface),
            None => WaylandWindow::new(opts.surface),
        }
        .map_err(|e| format!("cannot open a Wayland surface: {e}"))?;
        Self::with_window(win, spec, uncapped, want_gpu)
    }

    /// Wrap an already created window in a presenter.
    ///
    /// `want_gpu` asks for the accelerated presenter; a surface without one still presents
    /// through the CPU rasterizer, which is what a dialog opened by a CPU surface uses.
    fn with_window(
        win: WaylandWindow,
        spec: SurfaceSpec,
        uncapped: bool,
        want_gpu: bool,
    ) -> Result<Self, String> {
        #[cfg(feature = "gpu")]
        let (win, gpu) = {
            let mut win = win;
            let gpu = if want_gpu {
                let config = GpuWindowConfig {
                    colour: spec.colour,
                    ..GpuWindowConfig::default()
                };
                match GpuWindow::open(&mut win, config) {
                    Ok(gpu) => Some(gpu),
                    Err(e) => {
                        return Err(format!(
                            "GPU presenter unavailable: {e}\nset the CPU presenter to run without it"
                        ));
                    }
                }
            } else {
                None
            };
            (win, gpu)
        };
        #[cfg(not(feature = "gpu"))]
        let _ = (want_gpu, &spec);
        Ok(Self {
            #[cfg(feature = "gpu")]
            gpu,
            driver: Driver::new().uncapped(uncapped),
            #[cfg(feature = "gpu")]
            spec,
            win,
            pointer: None,
            wake: None,
            chooser: std::cell::RefCell::new(crate::chooser::PortalChooser::default()),
        })
    }

    /// Give this surface the backend's wake counter, so a portal answer can end the wait.
    pub(crate) fn set_wake(&mut self, wake: Option<Arc<OwnedFd>>) {
        self.win.set_event_wake(wake.clone());
        self.wake = wake;
    }

    /// The pointer to build the next frame with, overriding the seat's — scripted input
    /// needs it, or the frame snaps back to wherever the real cursor is.
    pub fn set_pointer(&mut self, pointer: Option<Point>) {
        self.pointer = pointer;
    }

    /// The GPU renderer's name and node, when one is in use.
    pub fn presenter_name(&self) -> Option<String> {
        #[cfg(feature = "gpu")]
        {
            self.gpu
                .as_ref()
                .map(|g| format!("{} ({})", g.renderer_name(), g.node()))
        }
        #[cfg(not(feature = "gpu"))]
        {
            None
        }
    }

    pub fn window(&self) -> &WaylandWindow {
        &self.win
    }

    pub fn window_mut(&mut self) -> &mut WaylandWindow {
        &mut self.win
    }

    /// The connection this surface runs on; see [`WaylandLink`](crate::link::WaylandLink).
    pub fn link(&self) -> crate::link::WaylandLink {
        self.win.link()
    }

    #[cfg(feature = "gpu")]
    pub fn gpu_mut(&mut self) -> Option<&mut GpuWindow> {
        self.gpu.as_mut()
    }

    pub fn finished(&self) -> bool {
        self.win.should_close()
    }

    /// How long the last turn waited for a frame callback; a long one means a stalled output.
    pub fn last_wait(&self) -> Duration {
        self.driver.last_wait()
    }

    /// Frame waits so far and their total, for the host's exit line.
    pub fn wait_stats(&self) -> (Duration, u32) {
        self.driver.wait_stats()
    }

    /// Events the last turn took from the window and dispatched to the app.
    pub fn events(&self) -> &[ui_core::Event] {
        self.driver.events()
    }

    /// One non-blocking turn: dispatch what arrived and draw if a frame is due.
    ///
    /// The loop's form. It never waits — polling the connection is the loop's job — so it
    /// can be called for every surface of a process in turn.
    pub fn step_with<A: App>(&mut self, lp: &mut AppLoop<A>) -> Result<Tick, String> {
        self.win
            .pump_checked()
            .map_err(|error| format!("wayland: {error}"))?;
        self.win.service_paste();
        Driver::flush_output(lp, &mut self.win);
        if self.finished() {
            return Ok(Tick::default());
        }
        let pointer = match self.driver.decide(lp, &mut self.win) {
            Turn::Draw { pointer } => pointer,
            Turn::Idle | Turn::Waiting => return Ok(Tick::default()),
        };
        self.draw(lp, pointer)
    }

    /// Intake, decide, draw and pace — everything a frame needs, waiting included.
    ///
    /// The single-surface form: scripted probes and tests drive one session themselves.
    pub fn tick_with<A: App>(&mut self, lp: &mut AppLoop<A>) -> Result<Tick, String> {
        Driver::flush_output(lp, &mut self.win);
        if self.finished() {
            return Ok(Tick::default());
        }
        let pointer = match self.driver.step(lp, &mut self.win) {
            Turn::Draw { pointer } => pointer,
            Turn::Idle | Turn::Waiting => return Ok(Tick::default()),
        };
        let tick = self.draw(lp, pointer)?;
        self.driver.pace(&mut self.win);
        Ok(tick)
    }

    fn draw<A: App>(
        &mut self,
        lp: &mut AppLoop<A>,
        pointer: Option<Point>,
    ) -> Result<Tick, String> {
        // A scripted pointer wins over the seat's, which the driver just read.
        let pointer = self.pointer.take().or(pointer);
        #[cfg(feature = "gpu")]
        let framed = match self.gpu.as_mut() {
            Some(gpu) => {
                let mut target = GpuTarget {
                    win: &mut self.win,
                    gpu,
                };
                lp.frame_scene(&mut target, pointer)
            }
            None => {
                let outcome = lp.frame(&mut self.win, pointer);
                Ok(ui_platform::view::SceneFrameOutcome {
                    outcome,
                    presented: None,
                })
            }
        }?;
        #[cfg(not(feature = "gpu"))]
        let framed = {
            let outcome = lp.frame(&mut self.win, pointer);
            Ok::<_, String>(ui_platform::view::SceneFrameOutcome {
                outcome,
                presented: None,
            })
        }?;
        Driver::flush_output(lp, &mut self.win);
        if self.finished() {
            return Ok(Tick {
                drew: true,
                outcome: Some(framed.outcome),
                presented: framed.presented,
                pointer,
            });
        }
        // A platform menu is the Windows shell's; this backend answers no shell host, so no
        // build here asks for one. The slot is emptied so a request cannot outlive its turn.
        lp.take_shell_menu();
        self.win.set_drop_effect(lp.drop_effect());
        // A drag that asked to leave the app becomes the compositor's; the outcome comes
        // back as an event once the target is done with it.
        if let Some(drag) = lp.take_native_drag()
            && !self.win.begin_drag(drag)
        {
            // The host refused, so the gesture ends without a drop.
            lp.dispatch(ui_core::Event::Dnd(ui_core::DndEvent::Finished {
                outcome: None,
            }));
            lp.request_frame();
        }
        Ok(Tick {
            drew: true,
            outcome: Some(framed.outcome),
            presented: framed.presented,
            pointer,
        })
    }
}

/// A panel's own surface: the engine paints it, this presenter shows it and routes its input.
///
/// The panel's subtree lives in the parent's tree, so this is not a second engine: what
/// arrives here is shifted back into that tree and dispatched to the same app.
#[cfg(feature = "gpu")]
pub struct PopupPresenter {
    gpu: GpuWindow,
    win: WaylandWindow,
    /// What the popup was opened as, so a panel inside it is named the same way.
    spec: SurfaceSpec,
    node: ui_core::NodeId,
    /// The tree origin of the surface this popup hangs from.
    parent_origin: Point,
    request: PopupSpec,
    configured: Option<ui_core::Rect>,
    /// Where the panel's subtree stands in the parent tree's coordinates.
    origin: Point,
    /// The build whose panel list this surface last showed.
    presented: Option<u64>,
    /// The compositor took the popup back; the host dismisses the panel.
    closed: bool,
    /// Whether this surface is a window rather than a popup: the compositor owns its size,
    /// so a changed panel asks for a new surface instead of a resize.
    window: bool,
}

#[cfg(feature = "gpu")]
impl Drop for PopupPresenter {
    fn drop(&mut self) {
        self.win.release_dialog();
    }
}

/// The surface spec a panel's window is opened with.
#[cfg(feature = "gpu")]
fn popup_surface_spec(parent: &SurfaceSpec, spec: PopupSpec) -> SurfaceSpec {
    SurfaceSpec {
        app_id: parent.app_id.clone(),
        name: parent.name.clone(),
        role: SurfaceRole::Window {
            size: (
                spec.rect.size.w.round().max(1.0) as u32,
                spec.rect.size.h.round().max(1.0) as u32,
            ),
        },
        min_size: None,
        // A panel is the parent surface's chrome, and shows what the parent shows.
        colour: parent.colour,
    }
}

/// Open a popup hung off `parent_window` that shows the panel `node`.
///
/// `spec` is in the parent presentation's coordinates, so the panel's place in the tree is
/// that offset from `parent_origin`.
#[cfg(feature = "gpu")]
fn open_panel(
    parent_window: &WaylandWindow,
    parent_spec: &SurfaceSpec,
    parent_origin: Point,
    node: ui_core::NodeId,
    spec: PopupSpec,
    grab_serial: u32,
) -> Result<PopupPresenter, String> {
    let surface = popup_surface_spec(parent_spec, spec);
    let grab_serial = if spec.interactive { grab_serial } else { 0 };
    let mut win = WaylandWindow::create_popup(parent_window, surface.clone(), spec, grab_serial)
        .map_err(|e| format!("cannot open a popup surface: {e}"))?;
    let config = GpuWindowConfig {
        colour: surface.colour,
        ..GpuWindowConfig::default()
    };
    let gpu =
        GpuWindow::open(&mut win, config).map_err(|e| format!("GPU presenter unavailable: {e}"))?;
    Ok(PopupPresenter {
        gpu,
        win,
        spec: surface,
        node,
        parent_origin,
        request: spec,
        configured: None,
        origin: parent_origin + spec.rect.origin,
        presented: None,
        closed: false,
        window: false,
    })
}

/// Open a floating window hung off `parent_window` that shows the panel `node`.
#[cfg(feature = "gpu")]
fn open_panel_window(
    parent_window: &WaylandWindow,
    parent_spec: &SurfaceSpec,
    parent_origin: Point,
    node: ui_core::NodeId,
    spec: PopupSpec,
    title: &str,
    modal: bool,
) -> Result<PopupPresenter, String> {
    let size = (
        spec.rect.size.w.round().max(1.0) as u32,
        spec.rect.size.h.round().max(1.0) as u32,
    );
    let surface = SurfaceSpec::dialog(parent_spec.app_id.clone(), title, size)
        .with_modal(modal)
        .with_colour(parent_spec.colour);
    let mut win = WaylandWindow::create_dialog(parent_window, surface.clone())
        .map_err(|e| format!("cannot open the panel's window: {e}"))?;
    // The panel is the window's whole content, so the compositor must not offer another size.
    win.set_content_size(size)
        .map_err(|e| format!("cannot pin the panel's window size: {e}"))?;
    let config = GpuWindowConfig {
        colour: surface.colour,
        ..GpuWindowConfig::default()
    };
    let gpu =
        GpuWindow::open(&mut win, config).map_err(|e| format!("GPU presenter unavailable: {e}"))?;
    Ok(PopupPresenter {
        gpu,
        win,
        spec: surface,
        node,
        parent_origin,
        request: spec,
        configured: None,
        origin: parent_origin + spec.rect.origin,
        presented: None,
        closed: false,
        window: true,
    })
}

/// Move an event's position from a panel's own space into the parent tree's.
#[cfg(feature = "gpu")]
fn shift(event: ui_core::Event, by: Point) -> ui_core::Event {
    use ui_core::Event;
    match event {
        Event::PointerMoved { pos } => Event::PointerMoved { pos: pos + by },
        Event::PointerPressed { pos, button } => Event::PointerPressed {
            pos: pos + by,
            button,
        },
        Event::PointerReleased { pos, button } => Event::PointerReleased {
            pos: pos + by,
            button,
        },
        Event::Scroll { pos, delta, input } => Event::Scroll {
            pos: pos + by,
            delta,
            input,
        },
        // DnD positions are surface-local too. Without the same shift a drop on a panel
        // resolves against the parent tree's origin and hits no drop target, leaving the
        // foreign drag session open until Escape closes the surface.
        Event::Dnd(ui_core::DndEvent::Entered {
            pos,
            types,
            effects,
        }) => Event::Dnd(ui_core::DndEvent::Entered {
            pos: pos + by,
            types,
            effects,
        }),
        Event::Dnd(ui_core::DndEvent::Over { pos }) => {
            Event::Dnd(ui_core::DndEvent::Over { pos: pos + by })
        }
        Event::Dnd(ui_core::DndEvent::Dropped {
            pos,
            data,
            button,
            performer,
        }) => Event::Dnd(ui_core::DndEvent::Dropped {
            pos: pos + by,
            data,
            button,
            performer,
        }),
        other => other,
    }
}

#[cfg(feature = "gpu")]
impl PopupPresenter {
    /// Feed what arrived on this surface into the tree the panel belongs to.
    ///
    /// A dispatch that can change the frame leaves the engine owing a build, which is what
    /// wakes the loop for it; a move over inert space asks for nothing.
    fn route_input(&mut self, engine: &mut Engine) {
        let origin = self.origin;
        for event in self.win.take_events() {
            engine.dispatch_panel(self.node, shift(event, origin));
        }
    }

    /// Show the shape the tree gives the pointer's place on the panel.
    fn follow_cursor(&mut self, engine: &Engine) {
        if let Some(at) = self.win.pointer() {
            self.win.set_cursor(engine.cursor_icon_at(at + self.origin));
        }
    }

    fn present(&mut self, engine: &Engine, frame: u64) -> Result<(), String> {
        let mut target = GpuTarget {
            win: &mut self.win,
            gpu: &mut self.gpu,
        };
        engine
            .present_panel(self.node, &mut target)
            .map_err(|e| format!("present failed: {e}"))?;
        self.presented = Some(frame);
        Ok(())
    }
}

#[cfg(feature = "gpu")]
impl SurfaceHandle for PopupPresenter {
    fn open_panel_window(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
        title: &str,
        modal: bool,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        open_panel_window(&self.win, &self.spec, self.origin, node, spec, title, modal)
            .map(|presenter| Box::new(presenter) as Box<dyn SurfaceHandle>)
    }

    fn intake(&mut self, engine: &mut Engine) -> Result<(), String> {
        self.win
            .pump_checked()
            .map_err(|error| format!("wayland: {error}"))?;
        if !self.window
            && let Some(rectangle) = self.win.take_popup_geometry()
        {
            self.configured = Some(rectangle);
            if self.request.resize {
                self.origin = self.parent_origin + rectangle.origin;
                engine.configure_popup(self.node, rectangle.translate(self.parent_origin));
            }
        }
        // A drop on this surface sends its offer to this window's data device. Without
        // servicing those pipes the engine never receives Dropped and the panel keeps
        // waiting for a drag that the compositor has already ended.
        self.win.service_paste();
        if self.win.should_close() {
            self.closed = true;
            return Ok(());
        }
        // A panel's own drag state needs the effect the engine resolved for the pointer;
        // only the root surface published it before, so a drop on a popup offered the
        // source the optimistic action chosen at `enter`.
        self.win.set_drop_effect(engine.drop_effect());
        self.route_input(engine);
        self.follow_cursor(engine);
        Ok(())
    }

    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String> {
        self.intake(engine)?;
        if self.closed {
            return Ok(SurfaceStep::default());
        }
        let frame = engine.frame_number();
        // Nothing new since the last show, nothing painted for it, or no frame window yet.
        if self.presented == Some(frame)
            || !self.win.can_draw()
            || !engine.panel_painted(self.node)
            || (self.request.resize && engine.popup_update_pending())
        {
            return Ok(SurfaceStep::default());
        }
        self.present(engine, frame)?;
        Ok(SurfaceStep { drew: true })
    }

    fn pointer(&self) -> Option<Point> {
        // The panel's own pointer is surface-local: the tree places the panel at `origin`.
        self.win.pointer().map(|local| local + self.origin)
    }

    fn next_deadline(&self, _engine: &Engine) -> Option<Instant> {
        [self.win.repeat_deadline(), self.win.paste_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    fn is_closed(&self) -> bool {
        self.closed || self.win.should_close()
    }

    /// Empty: the app is one, and its copy commands are drained by the surface that steps
    /// first — the parent's, which is the one that can serve them this same turn.
    fn take_copies(&mut self, _engine: &mut Engine) -> Vec<ClipboardCopy> {
        Vec::new()
    }

    /// A panel inside this one hangs off this surface, so the grab stays with the topmost.
    fn open_popup(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let grab = self.win.input_serial();
        let presenter = open_panel(&self.win, &self.spec, self.origin, node, spec, grab)?;
        Ok(Box::new(presenter))
    }

    fn reconfigure(&mut self, spec: PopupSpec) -> Result<(), String> {
        if self.window {
            // Where the window stands is the compositor's; its size follows its content, so
            // the constraints move with the panel instead of a new window being made.
            let size = (
                spec.rect.size.w.round().max(1.0) as u32,
                spec.rect.size.h.round().max(1.0) as u32,
            );
            let modal = self.spec.dialog_modal().unwrap_or(false);
            self.win.set_content_size(size)?;
            self.spec.role = SurfaceRole::Dialog { size, modal };
            self.request = spec;
            self.origin = self.parent_origin + spec.rect.origin;
            return Ok(());
        }
        let unchanged_anchor = self.request.anchor == spec.anchor
            && self.request.side == spec.side
            && self.request.align == spec.align
            && self.request.offset == spec.offset
            && self.request.resize == spec.resize
            && self.request.constraint == spec.constraint;
        self.request = spec;
        if unchanged_anchor
            && self.configured.is_some_and(|geometry| {
                geometry.origin.x == spec.rect.origin.x.round()
                    && geometry.origin.y == spec.rect.origin.y.round()
                    && geometry.size.w == spec.rect.size.w.round()
                    && geometry.size.h == spec.rect.size.h.round()
            })
        {
            return Ok(());
        }
        self.win.reposition_popup(spec)?;
        self.origin = self.parent_origin + spec.rect.origin;
        Ok(())
    }
}

impl<A: App> Session<A> {
    /// Open the surface and pick a presenter; the loop is the caller's, the lifecycle is not.
    pub fn open(lp: AppLoop<A>, opts: SessionOptions) -> Result<Self, String> {
        Ok(Self {
            lp,
            presenter: Presenter::open(opts)?,
        })
    }

    /// Open on an existing connection, so this session's surface is one of several.
    pub fn open_on(
        link: &crate::link::WaylandLink,
        lp: AppLoop<A>,
        opts: SessionOptions,
    ) -> Result<Self, String> {
        Ok(Self {
            lp,
            presenter: Presenter::open_on(link, opts)?,
        })
    }

    /// The pointer to build the next frame with, overriding the seat's — scripted input
    /// needs it, or the frame snaps back to wherever the real cursor is.
    pub fn set_pointer(&mut self, pointer: Option<Point>) {
        self.presenter.set_pointer(pointer);
    }

    pub fn presenter_name(&self) -> Option<String> {
        self.presenter.presenter_name()
    }

    pub fn lp(&self) -> &AppLoop<A> {
        &self.lp
    }

    pub fn lp_mut(&mut self) -> &mut AppLoop<A> {
        &mut self.lp
    }

    pub fn window(&self) -> &WaylandWindow {
        self.presenter.window()
    }

    pub fn window_mut(&mut self) -> &mut WaylandWindow {
        self.presenter.window_mut()
    }

    /// The connection the session runs on; see [`WaylandLink`](crate::link::WaylandLink).
    pub fn link(&self) -> crate::link::WaylandLink {
        self.presenter.link()
    }

    #[cfg(feature = "gpu")]
    pub fn gpu_mut(&mut self) -> Option<&mut GpuWindow> {
        self.presenter.gpu_mut()
    }

    /// All three at once, for host code that needs the engine and the window together
    /// (clipboard round-trips, synthetic input). Finish with them before calling `tick`.
    #[cfg(feature = "gpu")]
    pub fn split(&mut self) -> (&mut AppLoop<A>, &mut WaylandWindow, Option<&mut GpuWindow>) {
        let presenter = &mut self.presenter;
        (&mut self.lp, &mut presenter.win, presenter.gpu.as_mut())
    }

    pub fn finished(&self) -> bool {
        self.presenter.finished()
    }

    /// How long the last turn waited for a frame callback; a long one means a stalled output.
    pub fn last_wait(&self) -> Duration {
        self.presenter.last_wait()
    }

    /// Frame waits so far and their total, for the host's exit line.
    pub fn wait_stats(&self) -> (Duration, u32) {
        self.presenter.wait_stats()
    }

    /// Events the last turn took from the window and dispatched to the app.
    pub fn events(&self) -> &[ui_core::Event] {
        self.presenter.events()
    }

    /// One non-blocking turn: dispatch what arrived and draw if a frame is due.
    ///
    /// The loop's form. It never waits — polling the connection is the loop's job — so it
    /// can be called for every surface of a process in turn.
    pub fn step(&mut self) -> Result<Tick, String> {
        let result = self.presenter.step_with(&mut self.lp);
        self.publish_copies();
        result
    }

    /// Intake, decide, draw and pace — everything a frame needs, waiting included.
    ///
    /// The single-surface form: scripted probes and tests drive one session themselves.
    pub fn tick(&mut self) -> Result<Tick, String> {
        let result = self.presenter.tick_with(&mut self.lp);
        self.publish_copies();
        result
    }

    fn publish_copies(&mut self) {
        for copy in self.presenter.win.take_copies() {
            if copy.kind != ui_platform::clipboard::ClipboardKind::Selection
                || !self.presenter.win.write_clipboard(copy.content)
            {
                log::warn!("wayland: standalone session clipboard copy was refused");
            }
        }
    }
}

/// The Wayland answer to the surface an app is written against; see [`HostSession`].
impl<A: App> HostSession<A> for Session<A> {
    fn open(lp: AppLoop<A>, options: SessionOptions) -> Result<Self, String> {
        Session::open(lp, options)
    }

    fn tick(&mut self) -> Result<Tick, String> {
        Session::tick(self)
    }

    fn finished(&self) -> bool {
        Session::finished(self)
    }

    fn lp(&self) -> &AppLoop<A> {
        &self.lp
    }

    fn lp_mut(&mut self) -> &mut AppLoop<A> {
        &mut self.lp
    }

    fn set_pointer(&mut self, pointer: Option<Point>) {
        Session::set_pointer(self, pointer);
    }

    fn events(&self) -> &[ui_core::Event] {
        Session::events(self)
    }

    fn presenter_name(&self) -> Option<String> {
        Session::presenter_name(self)
    }

    fn last_wait(&self) -> Duration {
        Session::last_wait(self)
    }

    fn wait_stats(&self) -> (Duration, u32) {
        Session::wait_stats(self)
    }

    fn cpu_seconds(&self) -> Option<f64> {
        // Both halves of the process's tick counters; `/proc/self/stat` is the only clock
        // every Unix kernel offers without a syscall wrapper.
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        let fields: Vec<&str> = stat.split_whitespace().collect();
        let ticks: f64 = fields.get(13).and_then(|s| s.parse::<f64>().ok())?
            + fields.get(14).and_then(|s| s.parse::<f64>().ok())?;
        Some(ticks / 100.0)
    }

    fn logical_size(&self) -> (u32, u32) {
        self.presenter.win.logical_size()
    }

    fn scale(&self) -> f32 {
        self.presenter.win.scale()
    }

    fn request_close(&mut self) {
        self.presenter.win.request_close();
    }

    fn write_clipboard(&mut self, content: ui_core::input::clipboard::ClipboardContent) -> bool {
        self.presenter.win.write_clipboard(content)
    }

    fn request_paste(&mut self) -> bool {
        self.presenter.win.request_paste()
    }

    fn begin_drag(&mut self, drag: ui_platform::session::NativeDrag) -> bool {
        self.presenter.win.begin_drag(drag)
    }

    fn gpu_present(&self) -> bool {
        #[cfg(feature = "gpu")]
        {
            self.presenter.gpu.is_some()
        }
        #[cfg(not(feature = "gpu"))]
        {
            false
        }
    }

    fn set_supersample(&mut self, factor: u32) {
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.presenter.gpu.as_mut() {
            gpu.renderer_mut().set_supersample(factor);
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = factor;
        }
    }

    fn frame_callbacks(&mut self) -> u32 {
        self.presenter.win.take_frame_callbacks()
    }

    fn refresh_hz(&self) -> Option<f32> {
        self.presenter.win.refresh_hz()
    }

    fn dmabuf_stats(&self) -> Option<(usize, u32)> {
        Some((
            self.presenter.win.dmabuf_inflight(),
            self.presenter.win.dmabuf_releases(),
        ))
    }

    fn dump_frame(&mut self, path: &std::path::Path) -> Result<(), String> {
        #[cfg(feature = "gpu")]
        {
            fn stem(path: &std::path::Path) -> String {
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("frame")
                    .to_string()
            }
            // The layer dump goes beside the frame: one path names both pictures.
            let layer = path.with_file_name(format!("{}_layer.ppm", stem(path)));
            let Some(gpu) = self.presenter.gpu.as_mut() else {
                return Err(String::from(
                    "this session presents through the CPU rasterizer",
                ));
            };
            gpu.dump_ppm(path, &layer)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = path;
            Err(String::from("this build has no GPU presenter"))
        }
    }

    fn finish(&mut self) {
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.presenter.gpu.as_mut() {
            gpu.finish();
        }
    }
}

impl SurfaceHandle for Presenter {
    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String> {
        if let Some(runtime) = engine.legacy_mut() {
            return self
                .step_with(runtime)
                .map(|tick| SurfaceStep { drew: tick.drew });
        }
        self.win
            .pump_checked()
            .map_err(|error| format!("wayland: {error}"))?;
        self.win.service_paste();
        engine.flush_output(&mut self.win);
        if self.finished() {
            return Ok(SurfaceStep::default());
        }
        let pointer = match engine.decide(&mut self.driver, &mut self.win) {
            Turn::Draw { pointer } => self.pointer.take().or(pointer),
            Turn::Idle | Turn::Waiting => return Ok(SurfaceStep::default()),
        };
        #[cfg(feature = "gpu")]
        let result = match self.gpu.as_mut() {
            Some(gpu) => engine
                .frame_scene(
                    &mut GpuTarget {
                        win: &mut self.win,
                        gpu,
                    },
                    pointer,
                )
                .map(|_| ()),
            None => engine.frame(&mut self.win, pointer).map(|_| ()),
        };
        #[cfg(not(feature = "gpu"))]
        let result = engine.frame(&mut self.win, pointer).map(|_| ());
        engine.flush_output(&mut self.win);
        result?;
        if let Some(drag) = engine.take_native_drag()
            && !self.win.begin_drag(drag)
        {
            engine.dispatch(ui_core::Event::Dnd(ui_core::DndEvent::Finished {
                outcome: None,
            }));
            engine.request_frame();
        }
        Ok(SurfaceStep { drew: true })
    }

    fn pointer(&self) -> Option<Point> {
        self.win.pointer()
    }

    fn next_deadline(&self, _engine: &Engine) -> Option<Instant> {
        [
            self.driver.deadline(),
            self.win.paste_deadline(),
            self.win.repeat_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn is_closed(&self) -> bool {
        self.win.is_closed()
    }

    fn request_close(&mut self) {
        self.win.request_close();
    }

    fn take_close_request(&mut self) -> Option<ui_platform::app::CloseReason> {
        self.win.take_close_request()
    }

    fn set_min_size(&mut self, size: Option<(u32, u32)>) {
        // A layer surface is placed rather than sized, and says so by refusing here.
        if let Err(reason) = self.win.set_min_size(size) {
            log::warn!("ui-platform: the minimum size was not applied: {reason}");
        }
    }

    fn set_title(&mut self, title: &str) {
        self.win.set_title(title);
    }

    fn set_pointer_override(&mut self, pointer: Option<Point>) {
        self.set_pointer(pointer);
    }

    fn set_supersample(&mut self, factor: u32) {
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.renderer_mut().set_supersample(factor);
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = factor;
        }
    }

    fn dump_frame(&mut self, path: &std::path::Path) -> Result<(), String> {
        #[cfg(feature = "gpu")]
        {
            fn stem(path: &std::path::Path) -> String {
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("frame")
                    .to_string()
            }
            let layer = path.with_file_name(format!("{}_layer.ppm", stem(path)));
            let Some(gpu) = self.gpu.as_mut() else {
                return Err("this presentation uses the CPU rasterizer".into());
            };
            gpu.dump_ppm(path, &layer)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = path;
            Err("this build has no GPU presenter".into())
        }
    }

    /// A panel hung off this surface gets one of its own, with its own renderer.
    #[cfg(feature = "gpu")]
    fn open_popup(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        // Without a GPU there is no scene target to hand a panel's list to.
        if self.gpu.is_none() {
            return Err("the CPU presenter cannot show a panel in a surface of its own".into());
        }
        // The press that declared the panel, which is what a grab may carry.
        let grab = self.win.input_serial();
        let root = Point::new(0.0, 0.0);
        let presenter = open_panel(&self.win, &self.spec, root, node, spec, grab)?;
        Ok(Box::new(presenter))
    }

    /// A panel presented as a window: a toplevel floating beside this surface.
    #[cfg(feature = "gpu")]
    fn open_panel_window(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
        title: &str,
        modal: bool,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        if self.gpu.is_none() {
            return Err("the CPU presenter cannot show a panel in a window of its own".into());
        }
        let root = Point::new(0.0, 0.0);
        let presenter = open_panel_window(&self.win, &self.spec, root, node, spec, title, modal)?;
        Ok(Box::new(presenter))
    }

    /// A dialog belonging to this surface: a toplevel with this one as its transient parent.
    fn open_dialog(
        &mut self,
        spec: SurfaceSpec,
        options: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let win = WaylandWindow::create_dialog(&self.win, spec.clone())
            .map_err(|e| format!("cannot open a Wayland dialog: {e}"))?;
        // The dialog presents the way this surface does: accelerated when it has a GPU,
        // through the CPU rasterizer when it does not.
        #[cfg(feature = "gpu")]
        let want_gpu = self.gpu.is_some();
        #[cfg(not(feature = "gpu"))]
        let want_gpu = false;
        let mut presenter = Presenter::with_window(win, spec, options.uncapped, want_gpu)?;
        // A dialog answers for the same process, so its chooser ends the same wait.
        presenter.set_wake(self.wake.clone());
        Ok(Box::new(presenter))
    }

    /// The desktop's own chooser; `None` when no portal answers on this bus.
    fn chooser_capabilities(&self) -> Option<ChooserCapabilities> {
        self.chooser.borrow_mut().capabilities()
    }

    fn choose(&mut self, id: ChooserId, request: ChooserRequest) -> Result<(), ChooserError> {
        self.chooser
            .borrow_mut()
            .choose(id, request, self.wake.clone())
    }

    fn chooser_events(&mut self) -> Vec<(ChooserId, ChooserAnswer)> {
        self.chooser.borrow_mut().take_events()
    }

    /// Copies go to the process's clipboard host, not to this window's own source: a window
    /// that copied and closed would take the selection with it.
    fn take_copies(&mut self, engine: &mut Engine) -> Vec<ClipboardCopy> {
        engine.flush_output(&mut self.win);
        self.win.take_copies()
    }
}
