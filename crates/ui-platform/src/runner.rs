//! The process runner: one app, the backend, every window, and the loop between them.
//!
//! The host owns the wait and the platform surfaces. This module owns what an app wrote:
//! one instance drawn into every window, the windows it asked for, and the runtime changes
//! it made to the process-wide policies. All of it reaches the host through the turn hook,
//! which runs before a turn's surfaces step, so a window opened by a frame exists the next
//! frame.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

use ui_core::foundation::collections::{FastMap, FastSet};
use ui_core::{Event, Id, NodeKind};

use crate::app::{
    App, AppCtx, AppOptions, CloseReason, Control, Lane, QuitPolicy, Root, Script, Services,
    TrayOp, WindowCtx, WindowId,
};
use crate::chooser::ChooserAnswer;
use crate::element::{Container, Element};
use crate::host::{Backend, Host, OpenOptions, SurfaceId, WindowContent};
use crate::menu::MenuStyle;
use crate::view::App as ElementApp;

/// Run `app` until the process quits, on `backend`.
///
/// `launch` runs once, with the process's services and signal store, before the first frame;
/// it builds the app, which may open windows through `ctx`.
pub fn run<A: App + 'static>(
    backend: Box<dyn Backend>,
    options: AppOptions,
    launch: impl FnOnce(&mut AppCtx) -> Result<A, String>,
) -> Result<(), String> {
    run_process(backend, options, |cx| {
        launch(cx).map(Compatibility).map_err(Into::into)
    })
    .map_err(|error| error.to_string())
}

pub(crate) trait Process: 'static {
    fn content(
        _app: &Rc<RefCell<Self>>,
        _control: &Rc<RefCell<Control>>,
        _services: &Services,
        _id: WindowId,
        _retained: bool,
    ) -> Result<WindowContent, String>
    where
        Self: Sized,
    {
        Err("a retained window requires an independent root factory".into())
    }
    fn on_turn(&mut self, _cx: &mut AppCtx) {}
    fn window_closed(&mut self, _window: WindowId, _reason: CloseReason, _cx: &mut AppCtx) {}
    fn hotkey(&mut self, _id: ui_core::ShortcutId, _cx: &mut AppCtx) {}
    fn tray(&mut self, _id: crate::tray::TrayId, _event: crate::tray::TrayEvent, _cx: &mut AppCtx) {
    }
    fn message(&mut self, _bytes: &[u8], _reply: &mut dyn crate::ipc::Reply, _cx: &mut AppCtx) {}
    fn quit(&mut self, _cx: &mut AppCtx) {}
}

struct Compatibility<A>(A);

impl<A: App + 'static> Process for Compatibility<A> {
    fn content(
        app: &Rc<RefCell<Self>>,
        control: &Rc<RefCell<Control>>,
        services: &Services,
        id: WindowId,
        retained: bool,
    ) -> Result<WindowContent, String> {
        let app = Rc::clone(app);
        let control = Rc::clone(control);
        if retained {
            Ok(WindowContent::Retained(
                crate::retained_root::RetainedRoot::compatibility(Box::new(move |cx| {
                    match build_root(&app, &control, id, cx) {
                        Root::View(root) => root,
                        Root::Element(_) => {
                            log::error!("ui-platform: an element root reached a retained window");
                            ui_core::div().into()
                        }
                    }
                })),
            ))
        } else {
            Ok(WindowContent::Legacy(Box::new(ProcessView {
                app,
                control,
                services: services.clone(),
                id,
            })))
        }
    }
    fn on_turn(&mut self, cx: &mut AppCtx) {
        self.0.on_turn(cx);
    }
    fn window_closed(&mut self, window: WindowId, reason: CloseReason, cx: &mut AppCtx) {
        self.0.window_closed(window, reason, cx);
    }
    fn hotkey(&mut self, id: ui_core::ShortcutId, cx: &mut AppCtx) {
        self.0.hotkey(id, cx);
    }
    fn tray(&mut self, id: crate::tray::TrayId, event: crate::tray::TrayEvent, cx: &mut AppCtx) {
        self.0.tray(id, event, cx);
    }
    fn message(&mut self, bytes: &[u8], reply: &mut dyn crate::ipc::Reply, cx: &mut AppCtx) {
        self.0.message(bytes, reply, cx);
    }
    fn quit(&mut self, cx: &mut AppCtx) {
        self.0.quit(cx);
    }
}

pub(crate) fn run_process<A: Process>(
    backend: Box<dyn Backend>,
    options: AppOptions,
    launch: impl FnOnce(&mut AppCtx) -> Result<A, crate::application::Error>,
) -> Result<(), crate::application::Error> {
    let mut host = Host::new(backend);
    let capabilities = host.capabilities();
    let services = host.services();
    // Declared chords are part of what the process is; a desktop that refuses one is a
    // reason not to start rather than a silently missing feature.
    for (chord, id) in &options.hotkeys {
        host.bind_hotkey(*chord, *id)
            .map_err(|error| format!("the global hotkey {} could not be bound: {error:?}", id.0))?;
    }
    let system_theme = host.theme();
    let system_motion = host.reduced_motion();
    let system_languages = host.languages();
    let control = Rc::new(RefCell::new(Control::new(
        host.surface_counter(),
        host.tray_counter(),
        capabilities,
        system_theme,
        system_motion,
        system_languages,
        &options,
        &services,
    )));
    control.borrow_mut().outputs = host.outputs().to_vec();

    let first = options.window.clone().map(|window| {
        let id = control.borrow_mut().enqueue(window);
        id
    });

    let app = {
        let mut ctx = AppCtx::new(services.clone(), Rc::clone(&control));
        Rc::new(RefCell::new(launch(&mut ctx)?))
    };

    install_callbacks(
        &mut host,
        Rc::clone(&app),
        Rc::clone(&control),
        services.clone(),
    );

    if let Some(name) = options.channel.clone() {
        let channel_control = Rc::clone(&control);
        let channel_app = Rc::clone(&app);
        let channel_services = services.clone();
        host.listen(&name, move |reply, bytes, _message| {
            let mut ctx = AppCtx::new(channel_services.clone(), Rc::clone(&channel_control));
            channel_app.borrow_mut().message(bytes, reply, &mut ctx);
            invalidate_build_all_windows(&channel_control);
            crate::host::Effect::None
        })?;
    }

    let script = options.script.clone();
    let quit_policy = options.quit;
    let mut state = RunnerState::new(script.clone(), first);
    let hook_app = Rc::clone(&app);
    let hook_control = Rc::clone(&control);
    let hook_services = services.clone();
    host.set_turn_hook(move |host| {
        turn(
            host,
            &hook_app,
            &hook_control,
            &hook_services,
            script.as_ref(),
            quit_policy,
            &mut state,
        )
    });

    let result = host.run();
    drop(host);
    let (pending, owners) = {
        let mut control = control.borrow_mut();
        control.window_info.clear();
        control.open.clear();
        (
            std::mem::take(&mut control.pending),
            std::mem::take(&mut control.window_tasks),
        )
    };
    drop(pending);
    drop(owners);
    let mut ctx = AppCtx::new(services, Rc::clone(&control));
    app.borrow_mut().quit(&mut ctx);
    result?;
    Ok(())
}

fn install_callbacks<A: Process>(
    host: &mut Host,
    app: Rc<RefCell<A>>,
    control: Rc<RefCell<Control>>,
    services: Services,
) {
    let hotkey_services = services.clone();
    let hotkey_control = Rc::clone(&control);
    let hotkey_app = Rc::clone(&app);
    host.on_hotkey(move |id, message| {
        hotkey_control.borrow_mut().outputs = message.outputs().to_vec();
        let mut ctx = AppCtx::new(hotkey_services.clone(), Rc::clone(&hotkey_control));
        hotkey_app.borrow_mut().hotkey(id, &mut ctx);
        invalidate_build_all_windows(&hotkey_control);
        crate::host::Effect::None
    });

    let tray_control = Rc::clone(&control);
    let tray_app = Rc::clone(&app);
    host.on_tray(move |id, event, message| {
        tray_control.borrow_mut().outputs = message.outputs().to_vec();
        let mut ctx = AppCtx::new(services.clone(), Rc::clone(&tray_control));
        tray_app.borrow_mut().tray(id, event, &mut ctx);
        invalidate_build_all_windows(&tray_control);
        crate::host::Effect::None
    });
}

fn invalidate_build_all_windows(control: &Rc<RefCell<Control>>) {
    let mut control = control.borrow_mut();
    let open: Vec<WindowId> = control.open.iter().copied().collect();
    control.pending_builds.extend(open);
}

struct RunnerState {
    /// Windows the host actually opened; a queued one is not here until it is.
    opened: FastSet<WindowId>,
    had_windows: bool,
    applied_fonts: usize,
    applied_images: usize,
    applied_shortcuts: usize,
    events: VecDeque<Event>,
    script_pointer: Option<ui_core::foundation::geom::Point>,
    started: Instant,
    first_frame_at: Option<Instant>,
    dumped: bool,
    beat_at: Instant,
    beat_frames: u64,
    first_window: Option<WindowId>,
}

impl RunnerState {
    fn new(script: Option<Script>, first_window: Option<WindowId>) -> Self {
        let (events, script_pointer) = match script {
            Some(script) => (script.events.into_iter().collect(), script.pointer),
            None => (VecDeque::new(), None),
        };
        let now = Instant::now();
        Self {
            opened: FastSet::default(),
            had_windows: false,
            applied_fonts: 0,
            applied_images: 0,
            applied_shortcuts: 0,
            events,
            script_pointer,
            started: now,
            first_frame_at: None,
            dumped: false,
            beat_at: now,
            beat_frames: 0,
            first_window,
        }
    }
}

fn turn<A: Process>(
    host: &mut Host,
    app: &Rc<RefCell<A>>,
    control: &Rc<RefCell<Control>>,
    services: &Services,
    script: Option<&Script>,
    quit_policy: QuitPolicy,
    state: &mut RunnerState,
) -> Result<(), String> {
    control.borrow_mut().refresh();
    control.borrow_mut().outputs = host.outputs().to_vec();
    let live: FastSet<WindowId> = host.surface_ids().into_iter().map(WindowId::from).collect();
    let reasons: FastMap<WindowId, CloseReason> = host
        .take_departed()
        .into_iter()
        .map(|(surface, reason)| (WindowId::from(surface), reason))
        .collect();

    // Report departures before acting on what the app asked for: the app's answer may open
    // the next window, and it must not see a closed one as still open. A window still in
    // the queue has not reached the host yet and cannot have departed.
    let closed: Vec<WindowId> = control
        .borrow()
        .open
        .iter()
        .copied()
        .filter(|id| !live.contains(id) && state.opened.contains(id))
        .collect();
    if !closed.is_empty() {
        control.borrow_mut().open.retain(|id| !closed.contains(id));
        for id in closed {
            let owner = control.borrow_mut().window_tasks.remove(&id);
            drop(owner);
            state.opened.remove(&id);
            let reason = reasons.get(&id).copied().unwrap_or(CloseReason::Platform);
            let mut ctx = AppCtx::new(services.clone(), Rc::clone(control));
            app.borrow_mut().window_closed(id, reason, &mut ctx);
        }
        invalidate_build_all_windows(control);
    }
    if !live.is_empty() {
        state.had_windows = true;
    }

    apply_requests(host, control, app, services, state)?;

    // A window the app asked for is open once the host has it; the control's set is the
    // app's answer and the host's list is the truth. The two agree after the next turn.
    if script.is_some() {
        apply_script(host, script, state);
    }

    if quit_policy == QuitPolicy::LastWindowClosed && state.had_windows && host.surface_count() == 0
    {
        host.quit();
    }
    if control.borrow().quit {
        host.quit();
    }

    let mut ctx = AppCtx::new(services.clone(), Rc::clone(control));
    app.borrow_mut().on_turn(&mut ctx);
    Ok(())
}

fn apply_requests<A: Process>(
    host: &mut Host,
    control: &Rc<RefCell<Control>>,
    app: &Rc<RefCell<A>>,
    services: &Services,
    state: &mut RunnerState,
) -> Result<(), String> {
    let (
        pending,
        closes,
        frames,
        pending_builds,
        min_sizes,
        titles,
        stack,
        menu_style_changed,
        menu_labels_changed,
        unbind,
        hotkeys,
        unbind_hotkeys,
        new_trays,
        tray_ops,
        deadline,
        new_choosers,
        quit,
    ) = {
        let mut control = control.borrow_mut();
        (
            std::mem::take(&mut control.pending),
            std::mem::take(&mut control.close),
            std::mem::take(&mut control.frames),
            std::mem::take(&mut control.pending_builds),
            std::mem::take(&mut control.min_sizes),
            std::mem::take(&mut control.titles),
            control.font_stack.take(),
            std::mem::take(&mut control.menu_changed),
            std::mem::take(&mut control.labels_changed),
            std::mem::take(&mut control.unbind_shortcuts),
            std::mem::take(&mut control.hotkeys),
            std::mem::take(&mut control.unbind_hotkeys),
            std::mem::take(&mut control.new_trays),
            std::mem::take(&mut control.tray_ops),
            control.deadline.take(),
            std::mem::take(&mut control.new_choosers),
            std::mem::take(&mut control.quit),
        )
    };

    // Faces, pictures and chords added since the last turn reach the windows already open;
    // a window opened below receives the whole set at construction.
    let (fonts, images, shortcuts) = {
        let control = control.borrow();
        (
            control.fonts[state.applied_fonts.min(control.fonts.len())..].to_vec(),
            control.images[state.applied_images.min(control.images.len())..].to_vec(),
            control.shortcuts[state.applied_shortcuts.min(control.shortcuts.len())..].to_vec(),
        )
    };
    for face in fonts {
        host.register_font_all(face)?;
        state.applied_fonts += 1;
    }
    for image in images {
        host.register_image_all(image);
        state.applied_images += 1;
    }
    for (chord, id) in shortcuts {
        host.bind_shortcut_all(chord, id);
        state.applied_shortcuts += 1;
    }
    for id in unbind {
        host.unbind_shortcut_all(id);
    }
    for (chord, id) in hotkeys {
        if let Err(error) = host.bind_hotkey(chord, id) {
            log::warn!(
                "ui-platform: the global hotkey {} could not be bound: {error:?}",
                id.0
            );
        }
    }
    for id in unbind_hotkeys {
        host.unbind_hotkey(id);
    }
    for (id, icon) in new_trays {
        match host.tray_at(id, icon) {
            Ok(tray) => control.borrow_mut().trays.push(tray),
            Err(reason) => log::warn!("ui-platform: a tray icon could not be created: {reason}"),
        }
    }
    for op in tray_ops {
        let mut held = control.borrow_mut();
        apply_tray_op(&mut held, op);
    }
    if let Some(stack) = stack {
        let borrowing: Vec<&str> = stack.iter().map(String::as_str).collect();
        host.set_font_stack_all(&borrowing);
        control.borrow_mut().stack = stack;
    }
    if menu_style_changed {
        let style = control.borrow().menu_style.clone();
        if let Some(style) = style {
            host.set_menu_style_all(style);
        }
    }
    if menu_labels_changed {
        let labels = control.borrow().text_menu_labels.clone();
        host.set_menu_labels_all(labels);
    }
    for (id, size) in min_sizes {
        host.set_surface_min_size(SurfaceId::from_window(id), size);
    }
    for (id, title) in titles {
        host.set_surface_title(SurfaceId::from_window(id), &title);
    }
    for id in pending_builds {
        host.invalidate_surface_build(SurfaceId::from_window(id));
    }
    for id in frames {
        host.request_surface_frame(SurfaceId::from_window(id));
    }
    for (id, _reason) in closes {
        host.close_surface(SurfaceId::from_window(id));
    }
    if quit {
        host.quit();
    }
    if let Some(at) = deadline {
        host.set_deadline(at);
    }

    for window in pending {
        let id = window.id;
        if window
            .factory
            .as_ref()
            .is_some_and(|factory| factory.cancelled())
        {
            if let Some(factory) = window.factory {
                factory.fail(crate::application::WindowOpenError::Cancelled);
            }
            control.borrow_mut().open.remove(&id);
            control.borrow_mut().window_tasks.remove(&id);
            continue;
        }
        let mut options = open_options(control);
        options.tasks = control.borrow().window_tasks.get(&id).map_or_else(
            ui_core::TaskScope::default,
            ui_core::tasks::TaskOwner::scope,
        );
        options.template = window.factory.is_some() || window.options.lane == Lane::Template;
        let opening = window.factory.as_ref().map(|factory| factory.observer());
        let content = if let Some(factory) = window.factory {
            WindowContent::Retained(factory.into_root())
        } else {
            A::content(app, control, services, id, options.template)?
        };
        let spec = window.options.spec.clone();
        let surface = SurfaceId::from_window(id);
        let parent_closed = window
            .options
            .parent
            .is_some_and(|parent| !control.borrow().open.contains(&parent));
        let opened = match window.options.parent {
            Some(parent) if control.borrow().open.contains(&parent) => host.open_dialog_at(
                surface,
                SurfaceId::from_window(parent),
                spec,
                options,
                content,
            ),
            Some(_) => Err("the window's parent is no longer open".to_string()),
            None => host.open_at(surface, spec, options, content),
        };
        match opened {
            Ok(_) => {
                state.opened.insert(id);
            }
            Err(reason) => {
                if let Some(opening) = opening {
                    opening.fail(if parent_closed {
                        crate::application::WindowOpenError::ParentClosed
                    } else {
                        crate::application::WindowOpenError::Platform(reason)
                    });
                    control.borrow_mut().open.remove(&id);
                    control.borrow_mut().window_tasks.remove(&id);
                    continue;
                }
                let first = state.first_window == Some(id);
                if first {
                    return Err(format!("the first window could not be opened: {reason}"));
                }
                log::warn!("ui-platform: a window could not be opened: {reason}");
                let owner = control.borrow_mut().window_tasks.remove(&id);
                drop(owner);
                control.borrow_mut().open.remove(&id);
                let mut ctx = AppCtx::new(services.clone(), Rc::clone(control));
                app.borrow_mut()
                    .window_closed(id, CloseReason::Platform, &mut ctx);
            }
        }
    }

    for chooser in new_choosers {
        let slot = Rc::new(RefCell::new(Some(chooser.done)));
        let answer_slot = Rc::clone(&slot);
        let surface = SurfaceId::from_window(chooser.window);
        let started = host
            .context()
            .choose_native(surface, chooser.request, move |answer| {
                if let Some(done) = answer_slot.borrow_mut().take() {
                    done(answer);
                }
            });
        if let Err(error) = started
            && let Some(done) = slot.borrow_mut().take()
        {
            // A caller asking for the platform's dialog has to hear that none started; the
            // drawn picker is what it falls back to.
            done(ChooserAnswer::native(Err(error)));
        }
    }
    Ok(())
}

fn apply_tray_op(control: &mut Control, op: TrayOp) {
    if let TrayOp::Remove(id) = op {
        // Dropping the handle is what takes the icon out of the notification area.
        control.trays.retain(|tray| tray.id() != id);
        return;
    }
    let id = op.id();
    // A change to an icon the platform refused, or one removed in the same turn, has
    // nothing to apply to.
    let Some(tray) = control.trays.iter_mut().find(|tray| tray.id() == id) else {
        return;
    };
    match op {
        TrayOp::Icon(_, icon) => {
            if let Err(reason) = tray.set_icon(icon) {
                log::warn!("ui-platform: a tray icon was not changed: {reason}");
            }
        }
        TrayOp::Tooltip(_, tooltip) => tray.set_tooltip(&tooltip),
        TrayOp::Menu(_, menu) => tray.set_menu(menu),
        TrayOp::Visible(_, visible) => tray.set_visible(visible),
        TrayOp::Remove(_) => {}
    }
}

fn open_options(control: &Rc<RefCell<Control>>) -> OpenOptions {
    let control = control.borrow();
    OpenOptions {
        uncapped: control.renderer.uncapped,
        cpu_presenter: control.renderer.cpu_presenter,
        supersample: control.renderer.supersample.max(1),
        images: control.images.clone(),
        shortcuts: control.shortcuts.clone(),
        fonts: control.fonts.clone(),
        stack: control.stack.clone(),
        menu_style: control.menu_style.clone(),
        text_menu_labels: control.text_menu_labels.clone(),
        // Per-window lane and the process store are filled in where the window is opened.
        template: false,
        signals: Some(Rc::clone(&control.signals)),
        tasks: ui_core::TaskScope::default(),
        style_resolver: control.style_resolver.clone(),
        style_env: control.style_env.clone(),
    }
}

fn apply_script(host: &mut Host, script: Option<&Script>, state: &mut RunnerState) {
    let Some(script) = script else {
        return;
    };
    let now = Instant::now();
    let frames = host.frames_presented();
    if frames > 0 && state.first_frame_at.is_none() {
        state.first_frame_at = Some(now);
    }
    if let Some(path) = &script.dump
        && frames > 0
        && !state.dumped
    {
        state.dumped = true;
        host.dump_first(path);
        println!("dumped {}", path.display());
    }
    if frames > 0
        && let Some(event) = state.events.pop_front()
    {
        if let Some(pos) = event.pos() {
            state.script_pointer = Some(pos);
        }
        host.dispatch_first(event);
    }
    // Once the script runs out the seat's pointer takes over again, unless the script named
    // a point to leave the pointer at.
    if state.events.is_empty() && script.pointer.is_none() {
        state.script_pointer = None;
    }
    host.set_pointer_override_all(state.script_pointer);
    if script
        .duration
        .is_some_and(|duration| now.duration_since(state.started) >= duration)
    {
        host.quit();
    }
    if let Some(close_after) = script.close_after
        && state
            .first_frame_at
            .is_some_and(|at| now.duration_since(at) >= close_after)
    {
        host.quit();
    }
    if script.heartbeat && now.duration_since(state.beat_at).as_secs() >= 1 {
        let frames = host.frames_presented();
        let per_second = frames.saturating_sub(state.beat_frames);
        eprintln!("[hb] frames={frames} ({per_second}/s)");
        state.beat_at = now;
        state.beat_frames = frames;
    }
}

/// The app's view, as the engine that presents one window sees it.
struct ProcessView<A: App + 'static> {
    app: Rc<RefCell<Compatibility<A>>>,
    control: Rc<RefCell<Control>>,
    services: Services,
    id: WindowId,
}

fn build_root<A: App>(
    app: &Rc<RefCell<Compatibility<A>>>,
    control: &Rc<RefCell<Control>>,
    id: WindowId,
    cx: &mut ui_core::Cx<'_>,
) -> Root {
    let mut window = WindowCtx::new(
        id,
        (cx.width(), cx.height()),
        cx.scale(),
        Rc::clone(control),
    );
    app.borrow_mut().0.view(&mut window, cx)
}

impl<A: App + 'static> ElementApp for ProcessView<A> {
    fn view(&mut self, cx: &mut ui_core::cx::Cx<'_>) -> Box<dyn Element> {
        match build_root(&self.app, &self.control, self.id, cx) {
            Root::Element(element) => element,
            Root::View(_view) => {
                // The window was opened on the element lane; a template root here is a bug
                // in the app, and painting nothing is the least misleading answer.
                log::error!("ui-platform: a template root reached the element engine");
                Box::new(Container::new(Id::str("ui-template"), NodeKind::Column))
            }
        }
    }

    fn root(&mut self, cx: &mut ui_core::cx::Cx<'_>) -> Root {
        build_root(&self.app, &self.control, self.id, cx)
    }

    fn changed(&mut self, id: Id, change: ui_core::input::change::Change) -> bool {
        let mut ctx = AppCtx::new(self.services.clone(), Rc::clone(&self.control));
        self.app
            .borrow_mut()
            .0
            .changed(self.id, id, change, &mut ctx)
    }

    fn shortcut(
        &mut self,
        id: ui_core::input::shortcut::ShortcutId,
        held: ui_core::Modifiers,
    ) -> bool {
        let mut ctx = AppCtx::new(self.services.clone(), Rc::clone(&self.control));
        self.app
            .borrow_mut()
            .0
            .shortcut(self.id, id, held, &mut ctx)
    }

    fn menu_style(&self) -> Option<MenuStyle> {
        self.app.borrow().0.menu_style(self.id)
    }
}
