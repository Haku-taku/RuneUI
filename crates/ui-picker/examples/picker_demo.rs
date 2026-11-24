//! A window that opens the file picker: a dialog window per pack, and the in-window fallback.
//!
//! Run in a nested session: `cargo run --release -p ui-picker --example picker_demo`.
//! Knobs: `PICKER_DEMO_START=/some/dir` (default: the home place), `PICKER_DEMO_SECONDS=n`
//! (default: run until the windows close) for a scripted bound, `PICKER_DEMO_MODELESS=1` for
//! a dialog that does not hold the parent,
//! `PICKER_DEMO_INLINE=1` to draw the in-window fallback without asking the host for a
//! dialog, `PICKER_DEMO_OPEN=0|1|2` (MD3, Fluent, Glass) to open one without a click,
//! `PICKER_DEMO_DARK=0|1` to seed the appearance instead of the system's preference, and
//! `PICKER_DEMO_MODE=open|open-files|folder|folders|save|save-files` to pick the variant.
//! `PICKER_DEMO_EXTRAS=1` adds a caller place and two extra controls, which the platform
//! dialogs do not offer. `PICKER_DEMO_NATIVE=1` asks the platform's own chooser through
//! `AppCtx::choose_native` and draws the same request when it refuses.
//! `PICKER_DEMO_LOG=debug` prints the platform's own steps to the
//! console, which is how a freeze is pinned to the call it is stuck in.
//!
//! What only the screen can show: the dialog sits above the parent and holds its input while
//! open; the rows' icons and thumbnails; the sidebar disappearing when the dialog is narrowed.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::geom::{Color, Corners, Insets};
use ui_core::layout::{AxisSize, Grow, SizeClass};
use ui_core::Props;
use ui_core::{CursorShape, Decl, Env, Id, ModalTarget, MotionPreference, NodeKind, Sense};
use ui_design::{Appearance, CommonColor, CommonMetric};
use ui_host::{
    App, AppCtx, AppOptions, CloseReason, Root, Script, WindowCtx, WindowId, WindowOptions,
};
use ui_i18n::{Args, Language, LanguageChoice, Msg};
use ui_platform::chooser::{
    ChoiceOption, ChooserChoice, ChooserError, ChooserMode, ChooserPlace, ChooserRequest,
    ChooserSelection, FileTypeFilter,
};
use ui_platform::places::Place;
use ui_platform::{Container, Element, from_decl};
use ui_picker::{MIN_SIZE, MenuStyleOf, PackOf, Picker, PickerOptions, PickerOutcome, PickerState};
use ui_style::{MotionName, StyleScope};
use ui_widgets::{Button, Cx, Pressable, Text};

const APP_ID: &str = "dev.crabsnap.ui.picker-demo";
const PARENT_SIZE: (u32, u32) = (760, 520);
const DIALOG_SIZE: (u32, u32) = (900, 600);
/// The inset the in-window fallback leaves around itself, so it reads as a modal rather than
/// as the page.
const FALLBACK_INSET: f32 = 48.0;

/// What the page and the turn handler share.
#[derive(Default)]
struct Shared {
    /// The pack index the next picker opens with; `None` means nothing was asked for.
    pack: Option<usize>,
    /// A pack whose native chooser refused the request; the next turn draws it instead.
    fallback: Option<usize>,
    /// The appearance both the page and the next picker draw in.
    dark: bool,
    /// The last answer, for the page to show. One type for both implementations, which is
    /// what the demo is here to check.
    outcome: Option<Result<ChooserSelection, ChooserError>>,
}

type SharedHandle = Rc<RefCell<Shared>>;

/// Print the platform's warnings: a surface that is retired says why, so a demo that stops
/// answering leaves a line in the console instead of only a frozen window.
struct ConsoleLog;

impl log::Log for ConsoleLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("{}: {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

fn install_logging() {
    static LOG: ConsoleLog = ConsoleLog;
    let _ = log::set_logger(&LOG);
    // `PICKER_DEMO_LOG=debug` names the step a freeze happened in; warnings are the default.
    let level = match std::env::var("PICKER_DEMO_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("info") => log::LevelFilter::Info,
        Ok("off") => log::LevelFilter::Off,
        _ => log::LevelFilter::Warn,
    };
    log::set_max_level(level);
}

/// The drawn picker's answer in the contract's terms, so the readout has one shape.
fn outcome_result(outcome: PickerOutcome) -> Result<ChooserSelection, ChooserError> {
    match outcome {
        PickerOutcome::Selected(selection) => Ok(selection),
        PickerOutcome::Cancelled => Err(ChooserError::Cancelled),
    }
}

/// The picker running in a window of its own.
struct Detached {
    window: WindowId,
    /// The pack it draws with, so the engine's menus follow it.
    pack: usize,
    /// The appearance it opened in; the page's switch does not re-theme a live dialog.
    appearance: Appearance,
    state: PickerState,
    /// Whether it has drawn a frame; a window refused before its first frame moves in-window.
    shown: bool,
}

struct Demo {
    shared: SharedHandle,
    /// The page's window, which the dialog belongs to.
    parent: WindowId,
    /// The picker drawn in this window when no dialog window can exist.
    embedded: Option<PickerState>,
    detached: Option<Detached>,
    packs: [PackOf; 3],
    /// Each pack's engine-menu material, so a dialog's context menus follow its pack.
    menu_styles: [MenuStyleOf; 3],
    env: Arc<Env>,
    start: PathBuf,
    title: String,
    /// One request for both implementations: the drawn fallback must show what the native
    /// dialog would have been asked for, not a second configuration.
    request: ChooserRequest,
}

fn pack_button(index: usize) -> Id {
    Id::of(("demo/pack", index))
}

fn appearance_button(dark: bool) -> Id {
    Id::of(("demo/appearance", dark))
}

impl Demo {
    fn appearance(&self) -> Appearance {
        if self.shared.borrow().dark {
            Appearance::Dark
        } else {
            Appearance::Light
        }
    }

    /// The picker configured for `index` from the process's own services, drawn in
    /// `appearance`.
    fn picker_options(
        &self,
        index: usize,
        appearance: Appearance,
        ctx: &AppCtx,
    ) -> Result<PickerOptions, String> {
        let listings = ctx
            .listings()
            .ok_or("this host has no directory listing service")?;
        let searches = ctx
            .searches()
            .ok_or("this host has no recursive search service")?;
        let watches = ctx
            .watches()
            .ok_or("this host has no directory watch service")?;
        // A dialog is its own surface and cannot see this page's env, so the options state
        // the appearance the picker opens with; the language is the process's own.
        let scoped =
            ui_style::with_scope(Some(Arc::clone(&self.env)), StyleScope::new(appearance), ());
        let options = PickerOptions::new(
            listings,
            self.start.clone(),
            self.packs[index],
            self.menu_styles[index],
            scoped,
        )
        .places(ctx.places().to_vec())
        .devices(ctx.devices().to_vec())
        .volumes(ctx.volumes())
        .thumbnails(ctx.thumbnails())
        .file_icons(ctx.file_icons())
        .searches(searches)
        .watches(watches)
        .for_request(&self.request);
        // Dragging a row writes through the host's own service; a host without one leaves
        // the rows with no payload, which the dialog shows by refusing the drag.
        let options = match ctx.file_operations() {
            Some(operations) => options.file_operations(operations),
            None => options,
        };
        Ok(match ctx.shell_menu() {
            Some(menu) => options.shell_menu(menu),
            None => options,
        })
    }

    /// Open `index` the way this host allows: the platform's chooser, a dialog window, or
    /// this window.
    fn open_picker(&mut self, index: usize, ctx: &mut AppCtx) {
        // PICKER_DEMO_NATIVE=1 goes through the portable request instead of constructing the
        // picker directly: the native dialog answers when the platform has one, and the same
        // request falls back to this same drawn picker when it does not.
        if std::env::var("PICKER_DEMO_NATIVE").as_deref() != Ok("1") {
            self.show_drawn(index, ctx);
            return;
        }
        let shared = Rc::clone(&self.shared);
        ctx.choose_native(self.parent, self.request.clone(), move |answer| {
            let mut shared = shared.borrow_mut();
            match answer.result {
                Err(error) if error.offers_fallback() => shared.fallback = Some(index),
                result => shared.outcome = Some(result),
            }
        });
    }

    /// The drawn picker for `index`: a dialog window, or a modal in this window where the
    /// host has none.
    fn show_drawn(&mut self, index: usize, ctx: &mut AppCtx) {
        let appearance = self.appearance();
        let options = match self.picker_options(index, appearance, ctx) {
            Ok(options) => options,
            Err(reason) => {
                self.shared.borrow_mut().outcome = Some(Err(ChooserError::Failed(reason)));
                return;
            }
        };
        // The in-window fallback is what a host without dialog windows sees; asking for it
        // directly is the only way to exercise that path where the host can open one.
        let inline = std::env::var("PICKER_DEMO_INLINE").as_deref() == Ok("1")
            || !ctx.capabilities().dialog;
        if inline {
            self.embedded = Some(PickerState::new(options));
            ctx.request_frame(self.parent);
            return;
        }
        let modal = std::env::var("PICKER_DEMO_MODELESS").as_deref() != Ok("1");
        let handle = ctx.open_window(
            WindowOptions::dialog(APP_ID, self.title.clone(), DIALOG_SIZE, self.parent)
                .with_modal(modal)
                .with_min_size(MIN_SIZE),
        );
        self.detached = Some(Detached {
            window: handle.id(),
            pack: index,
            appearance,
            state: PickerState::new(options),
            shown: false,
        });
    }

    fn page(&self, cx: &mut Cx<'_, '_>, width: f32, height: f32) -> Box<dyn Element> {
        let pack = (self.packs[0])(self.appearance());
        let surface = pack.colour_or(
            CommonColor::Surface,
            Color::from_rgba8(24, 24, 28, 255),
        );
        let ink = pack.colour_or(CommonColor::OnSurface, Color::WHITE);
        let muted = pack.colour_or(CommonColor::TextMuted, Color::from_rgba8(170, 170, 180, 255));
        let radius = pack.metric_or(CommonMetric::Radius, 6.0);
        let title = pack.type_table.get(ui_style::TextRole::Title);
        let body = pack.type_table.get(ui_style::TextRole::Body);
        let caption = pack.type_table.get(ui_style::TextRole::Caption);
        let state_spec = pack.motion.get(MotionName::StateChange).spec;

        let mut children: Vec<Box<dyn Element>> = vec![
            from_decl(
                Text::new(
                    Id::str("demo/title"),
                    cx.t(Msg::PICKER_DEMO_TITLE).to_string(),
                    title.size,
                    ink,
                )
                .weight(title.weight)
                .resolve(),
            ),
            from_decl(
                Text::new(
                    Id::str("demo/hint"),
                    cx.t(Msg::PICKER_DEMO_HINT).to_string(),
                    body.size,
                    muted,
                )
                .max_width(width - 48.0)
                .resolve(),
            ),
        ];

        let mut packs: Vec<Box<dyn Element>> = Vec::new();
        for (index, label) in [
            Msg::GALLERY_STYLE_MD3,
            Msg::GALLERY_STYLE_FLUENT,
            Msg::GALLERY_STYLE_GLASS,
        ]
        .into_iter()
        .enumerate()
        {
            let id = pack_button(index);
            let state = cx.state(id);
            let lift = cx.at(id).animate(
                id.with("hover"),
                if state.hovered || state.pressed {
                    1.0
                } else {
                    0.0
                },
                state_spec,
            );
            // A bare `Decl` would paint and report nothing: the pack buttons are controls.
            let label = Button::new(id, cx.t(label).to_string())
                .resolve(state, pack, lift)
                .corners(Corners::all(radius));
            packs.push(cx.element(Box::new(Pressable::new(label))));
        }
        children.push(Box::new(
            Container::from_decl(Decl::container(Id::str("demo/packs"), NodeKind::Row).gap(8.0))
                .children(packs),
        ));

        let mut appearances: Vec<Box<dyn Element>> = Vec::new();
        for (dark, label) in [
            (false, Msg::GALLERY_APPEARANCE_LIGHT),
            (true, Msg::GALLERY_APPEARANCE_DARK),
        ] {
            let id = appearance_button(dark);
            let state = cx.state(id);
            let lift = cx.at(id).animate(
                id.with("hover"),
                if state.hovered || state.pressed {
                    1.0
                } else {
                    0.0
                },
                state_spec,
            );
            // The picker is its own surface and cannot see this page's env, so the demo
            // states the appearance the next picker opens with.
            let button = Button::new(id, cx.t(label).to_string())
                .resolve(state, pack, lift)
                .corners(Corners::all(radius));
            appearances.push(cx.element(Box::new(Pressable::new(button))));
        }
        children.push(Box::new(
            Container::from_decl(
                Decl::container(Id::str("demo/appearances"), NodeKind::Row).gap(8.0),
            )
            .children(appearances),
        ));

        let readout = {
            let shared = self.shared.borrow();
            match &shared.outcome {
                Some(Ok(selection)) => {
                    let text = selection
                        .paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let mut args = Args::new();
                    args.set("path", text.as_str());
                    Some(cx.t_args(Msg::PICKER_DEMO_CHOSEN, &args).to_string())
                }
                Some(Err(ChooserError::Cancelled)) => {
                    Some(cx.t(Msg::PICKER_DEMO_CANCELLED).to_string())
                }
                Some(Err(error)) => {
                    let reason = error.to_string();
                    let mut args = Args::new();
                    args.set("reason", reason.as_str());
                    Some(cx.t_args(Msg::PICKER_DEMO_FAILED, &args).to_string())
                }
                None => None,
            }
        };
        if let Some(readout) = readout {
            children.push(from_decl(
                Text::new(Id::str("demo/readout"), readout, caption.size, ink)
                    .max_width(width - 48.0)
                    .resolve(),
            ));
        }
        // The instruction is only true where a dialog window could not be opened; say so
        // instead of letting the reader wonder where the window went.
        if self.embedded.is_some() {
            children.push(from_decl(
                Text::new(
                    Id::str("demo/no-surface"),
                    cx.t(Msg::PICKER_DEMO_NO_SURFACE).to_string(),
                    caption.size,
                    muted,
                )
                .max_width(width - 48.0)
                .resolve(),
            ));
        }
        // A quiet strip keeps the page from collapsing to the top and marks the base surface.
        children.push(from_decl(
            Decl::container(Id::str("demo/fill"), NodeKind::Box).size(SizeClass {
                width: AxisSize::fill(0.0, 0.0),
                height: AxisSize::fill(0.0, 0.0),
                grow_x: Grow::No,
                grow_y: Grow::Yes,
            }),
        ));

        Box::new(
            Container::from_decl(
                Decl::container(Id::str("demo/page"), NodeKind::Column)
                    .size(SizeClass::fixed(width, height))
                    .background(surface, Corners::ZERO)
                    .padding(Insets::all(24.0))
                    .gap(12.0),
            )
            .children(children),
        )
    }
}

impl App for Demo {
    /// The page draws with the first pack; an open dialog states its own, and the engine's
    /// menu follows the window it belongs to.
    fn menu_style(&self, window: WindowId) -> Option<ui_widgets::MenuStyle> {
        let open = self
            .detached
            .as_ref()
            .filter(|detached| detached.window == window);
        let (index, appearance) = match open {
            Some(detached) => (detached.pack, detached.appearance),
            None => (0, self.appearance()),
        };
        Some((self.menu_styles[index])(appearance))
    }

    fn view(&mut self, window: &mut WindowCtx, cx: &mut ui_core::cx::Cx<'_>) -> Root {
        let width = cx.width() as f32;
        let height = cx.height() as f32;
        if self
            .detached
            .as_ref()
            .is_some_and(|detached| detached.window == window.id())
            && let Some(mut detached) = self.detached.take()
        {
            detached.shown = true;
            let inner = detached.state.view(cx, width, height);
            match detached.state.take_outcome() {
                Some(outcome) => {
                    self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
                    window.close();
                }
                None => self.detached = Some(detached),
            }
            return Root::Element(inner);
        }
        let mut finished = None;
        let scrim_pack = (self.packs[0])(self.appearance());
        // The modal is built first: a field's Enter can answer during the build, and this
        // frame is the one that must show the result instead of the closed modal.
        let modal = self.embedded.as_mut().map(|state| {
            let scrim = scrim_pack.colour_or(CommonColor::Scrim, Color::from_rgba8(0, 0, 0, 120));
            let inner = state.view(
                cx,
                (width - 2.0 * FALLBACK_INSET).max(360.0),
                (height - 2.0 * FALLBACK_INSET).max(240.0),
            );
            finished = state.take_outcome();
            // A global modal is placed on the window rect and centres its content with
            // growers, so the scrim is this node's own fill and the inset is these
            // spacers — a fixed-size child would sit at the window's top-left instead.
            Container::from_decl(
                Decl::container(Id::str("demo/modal"), NodeKind::Column)
                    .size(SizeClass::hug(0.0, 0.0))
                    .modal(ModalTarget::Global)
                    .cross_align(0.0)
                    .cross_pos(0.5)
                    .sense(Sense::CLICK)
                    .cursor(CursorShape::Arrow)
                    .background(scrim, Corners::ZERO),
            )
            .child(from_decl(grow_spacer(Id::str("demo/modal-pad-top"))))
            .child(inner)
            .child(from_decl(grow_spacer(Id::str("demo/modal-pad-bottom"))))
        });
        let modal = if let Some(outcome) = finished {
            self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
            self.embedded = None;
            None
        } else {
            modal
        };
        let page = {
            let mut widgets = Cx::new(cx, self.env.clone());
            self.page(&mut widgets, width, height)
        };
        let mut stack = Container::new(Id::str("demo/stack"), NodeKind::Stack)
            .size(SizeClass::fixed(width, height))
            .child(page);
        if let Some(modal) = modal {
            stack = stack.child(Box::new(modal));
        }
        Root::Element(Box::new(stack))
    }

    fn changed(
        &mut self,
        window: WindowId,
        id: Id,
        change: ui_core::Change,
        ctx: &mut AppCtx,
    ) -> bool {
        if let Some(mut detached) = self.detached.take() {
            if detached.window == window {
                let outcome = detached.state.changed(id, change);
                let dirty = detached.state.take_dirty();
                if let Some(outcome) = outcome {
                    self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
                    ctx.close(window);
                    return true;
                }
                self.detached = Some(detached);
                return dirty;
            }
            self.detached = Some(detached);
        }
        if matches!(change, ui_core::Change::Activated)
            && let Some(index) = (0..3).find(|index| pack_button(*index) == id)
        {
            self.shared.borrow_mut().pack = Some(index);
            return true;
        }
        if matches!(change, ui_core::Change::Activated)
            && (appearance_button(false) == id || appearance_button(true) == id)
        {
            self.shared.borrow_mut().dark = appearance_button(true) == id;
            return true;
        }
        let Some(state) = self.embedded.as_mut() else {
            return false;
        };
        let outcome = state.changed(id, change);
        let dirty = state.take_dirty();
        if let Some(outcome) = outcome {
            self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
            self.embedded = None;
            return true;
        }
        dirty
    }

    fn shortcut(
        &mut self,
        window: WindowId,
        id: ui_core::ShortcutId,
        held: ui_core::Modifiers,
        ctx: &mut AppCtx,
    ) -> bool {
        if let Some(mut detached) = self.detached.take() {
            if detached.window == window {
                let outcome = detached.state.shortcut(id, held);
                let dirty = detached.state.take_dirty();
                if let Some(outcome) = outcome {
                    self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
                    ctx.close(window);
                    return true;
                }
                self.detached = Some(detached);
                return dirty;
            }
            self.detached = Some(detached);
        }
        let Some(state) = self.embedded.as_mut() else {
            return false;
        };
        let outcome = state.shortcut(id, held);
        let dirty = state.take_dirty();
        if let Some(outcome) = outcome {
            self.shared.borrow_mut().outcome = Some(outcome_result(outcome));
            self.embedded = None;
            return true;
        }
        dirty
    }

    fn on_turn(&mut self, ctx: &mut AppCtx) {
        let (wanted, native_failed) = {
            let mut shared = self.shared.borrow_mut();
            match shared.fallback.take() {
                // The platform's chooser refused this request; asking it again would only
                // refuse again, so the same picker is drawn.
                Some(index) => (Some(index), true),
                None => (shared.pack.take(), false),
            }
        };
        let Some(index) = wanted else {
            return;
        };
        // A picker already on screen owns the answer it is going to give; a second one
        // would lose the first.
        if self.embedded.is_some() || self.detached.is_some() {
            return;
        }
        if native_failed {
            self.show_drawn(index, ctx);
        } else {
            self.open_picker(index, ctx);
        }
    }

    fn window_closed(&mut self, id: WindowId, reason: CloseReason, ctx: &mut AppCtx) {
        let Some(detached) = self.detached.take() else {
            return;
        };
        if detached.window != id {
            self.detached = Some(detached);
            return;
        }
        // A dialog window the platform refused never drew a frame; the picker it held moves
        // into this window, so the request still gets a face rather than a dead click.
        if !detached.shown && reason == CloseReason::Platform {
            eprintln!("picker_demo: drawing the picker in this window (the dialog window was refused)");
            self.embedded = Some(detached.state);
            // A refused window is not a departure the runner reports, so nothing else asks
            // the page to draw the modal.
            ctx.request_frame(self.parent);
        }
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("picker_demo: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    install_logging();
    const STACK: &[&str] = &[
        "Inter",
        "Noto Sans SC",
        "Noto Sans CJK SC",
        "MiSans VF",
        "HarmonyOS Sans SC",
    ];
    let mut options = AppOptions::new(WindowOptions::window(
        APP_ID,
        "crabsnap-ui   picker demo",
        PARENT_SIZE,
    ))
    .with_stack(STACK.iter().copied())
    .with_font(ui_host::FontFace {
        name: "Inter".to_string(),
        data: include_bytes!("../../assets/fonts/InterVariable.ttf")
            .as_slice()
            .into(),
    })
    .with_font(ui_host::FontFace {
        name: "Material Symbols Outlined".to_string(),
        data: include_bytes!("../../assets/fonts/MaterialSymbolsOutlined.ttf")
            .as_slice()
            .into(),
    });
    for (chord, id) in Picker::shortcuts() {
        options = options.with_shortcut(chord, id);
    }
    // Without a bound the demo runs until its windows close, which is what an interactive
    // look needs: a scripted run is the one that sets `PICKER_DEMO_SECONDS`.
    let seconds = std::env::var("PICKER_DEMO_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .map(Duration::from_secs_f32);
    options = options.with_script(Script {
        duration: seconds,
        ..Script::default()
    });
    ui_host::run(options, launch)
}

fn launch(ctx: &mut AppCtx) -> Result<Demo, String> {
    if ctx.listings().is_none() || ctx.searches().is_none() || ctx.watches().is_none() {
        return Err(
            "this host has no directory listing, recursive search and watch services".to_string(),
        );
    }
    let Some(parent) = ctx.windows().first().copied() else {
        return Err("the initial window was not opened".to_string());
    };
    // The platform keeps the preferred-UI-language list; the environment is only how a POSIX
    // session states it, and a Windows launch from the shell states nothing.
    let motion = MotionPreference {
        reduce: ctx.reduced_motion(),
        ..MotionPreference::default()
    };
    let env = language_env(&ctx.languages(), motion);
    // The page offers the switch, but the system's own preference is what the first frame
    // opens in; `PICKER_DEMO_DARK=0|1` seeds it for a screenshot without a click.
    let dark = match std::env::var("PICKER_DEMO_DARK").ok().as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => ctx.theme().is_dark(false),
    };
    let packs: [PackOf; 3] = [
        ui_widgets_md3::pack_of,
        ui_widgets_fluent::pack_of,
        ui_widgets_glass::pack_of,
    ];
    let menu_styles: [MenuStyleOf; 3] = [
        ui_widgets_md3::menu_style_of,
        ui_widgets_fluent::menu_style_of,
        ui_widgets_glass::menu_style_of,
    ];
    let start = start_directory(ctx.places());
    let title = dialog_title(&env);
    let request = demo_request(demo_mode(), &start, &title);
    let shared: SharedHandle = Rc::new(RefCell::new(Shared {
        dark,
        ..Shared::default()
    }));
    // `PICKER_DEMO_OPEN=0|1|2` opens a pack without a click, so a scripted run can screenshot
    // the dialog.
    if let Ok(value) = std::env::var("PICKER_DEMO_OPEN") {
        match value.parse::<usize>() {
            Ok(index) if index < 3 => shared.borrow_mut().pack = Some(index),
            _ => eprintln!("picker_demo: PICKER_DEMO_OPEN must be 0, 1 or 2, not {value:?}"),
        }
    }
    Ok(Demo {
        shared,
        parent,
        embedded: None,
        detached: None,
        packs,
        menu_styles,
        env: Arc::clone(&env),
        start,
        title,
        request,
    })
}

fn language_env(system: &[String], motion: MotionPreference) -> Arc<Env> {
    let mut props = Props::new();
    props.set(motion);
    match Language::builtin(LanguageChoice::Auto, system) {
        Ok(language) => Env::with_props(Some(Env::root()), language, props),
        Err(error) => {
            eprintln!("picker_demo: no built-in catalog ({error}); the dialog stays English");
            Env::with_props(Some(Env::root()), (), props)
        }
    }
}

/// The dialog's caption, resolved from the catalogue rather than written twice.
fn dialog_title(env: &Env) -> String {
    env.find::<Arc<Language>>()
        .map(|language| language.catalog().text(Msg::PICKER_OPEN).to_string())
        .unwrap_or_else(|| "Open".to_string())
}

/// A zero-basis grower: a modal's content is centred on the window by two of these.
fn grow_spacer(id: Id) -> Decl {
    Decl::container(id, NodeKind::Column).size(SizeClass {
        width: AxisSize::hug(0.0, 0.0),
        height: AxisSize::hug(0.0, 0.0),
        grow_x: Grow::No,
        grow_y: Grow::Yes,
    })
}

fn start_directory(places: &[Place]) -> PathBuf {
    if let Some(start) = std::env::var_os("PICKER_DEMO_START") {
        return PathBuf::from(start);
    }
    places
        .first()
        .map(|place| place.path.clone())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The variant `PICKER_DEMO_MODE` names, `OpenFile` when unset or misspelled.
fn demo_mode() -> ChooserMode {
    match std::env::var("PICKER_DEMO_MODE").as_deref() {
        Ok("open-files") => ChooserMode::OpenFiles,
        Ok("folder") => ChooserMode::SelectFolder,
        Ok("folders") => ChooserMode::SelectFolders,
        Ok("save") => ChooserMode::SaveFile,
        Ok("save-files") => ChooserMode::SaveFiles,
        Ok("open") | Ok("") | Err(_) => ChooserMode::OpenFile,
        Ok(other) => {
            eprintln!(
                "picker_demo: PICKER_DEMO_MODE must be open, open-files, folder, folders, save or save-files, not {other:?}"
            );
            ChooserMode::OpenFile
        }
    }
}

/// The one request both implementations run, so a variant is checked on the same terms.
fn demo_request(mode: ChooserMode, start: &Path, title: &str) -> ChooserRequest {
    let mut request = match mode {
        ChooserMode::OpenFile => ChooserRequest::open_file(start),
        ChooserMode::OpenFiles => ChooserRequest::open_files(start),
        ChooserMode::SelectFolder => ChooserRequest::select_folder(start),
        ChooserMode::SelectFolders => ChooserRequest::select_folders(start),
        ChooserMode::SaveFile => ChooserRequest::save_file(start.join("untitled.png")),
        ChooserMode::SaveFiles => ChooserRequest::save_files(
            start,
            vec!["untitled.png".to_string(), "notes.txt".to_string()],
        ),
    };
    request = request.title(title);
    if !mode.takes_directories() {
        request = request
            .filter(FileTypeFilter::all_files())
            // The second entry exercises the type menu and the MIME half of a filter.
            .filter(
                FileTypeFilter::new("Images", vec!["*.png".to_string(), "*.jpg".to_string()])
                    .mime_types(vec!["image/*".to_string()]),
            );
    }
    if std::env::var("PICKER_DEMO_EXTRAS").as_deref() == Ok("1") {
        request = request
            .place(ChooserPlace::new("Demo", start))
            .choice(ChooserChoice::select(
                "encoding",
                "Encoding",
                vec![
                    ChoiceOption::new("utf8", "Unicode (UTF-8)"),
                    ChoiceOption::new("latin1", "Western"),
                ],
                "utf8",
            ))
            .choice(ChooserChoice::boolean("keep", "Keep original", true));
    }
    request
}
