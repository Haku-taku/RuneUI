//! The frame driver: intake, demand, pacing — everything a loop would otherwise repeat.

use std::time::{Duration, Instant};

use ui_core::Event;
use ui_core::foundation::geom::Point;

use crate::clipboard::ClipboardCommand;
use crate::host_output::{HostOperation, HostOutput};

pub(crate) trait FrameRuntime {
    fn dispatch(&mut self, event: Event) -> bool;
    fn pointer_move_boundary(&self, _position: Point) -> bool {
        true
    }
    fn dispatch_pointer_moves(&mut self, positions: &[Point]) -> bool {
        let mut changed = false;
        for position in positions {
            changed |= self.dispatch(Event::PointerMoved { pos: *position });
        }
        changed
    }
    fn take_host_output(&mut self) -> HostOutput;
    fn request_frame(&mut self);
    fn take_dispatched(&mut self) -> bool;
    fn is_animating(&self) -> bool;
    fn next_wake(&self) -> Option<Duration>;
    fn set_scale(&mut self, scale: f32);
    fn input_method_state(&self) -> Option<crate::present::ImeState> {
        None
    }
}

/// What a driver needs from the platform window.
///
/// The window implements this once; an app never re-derives the loop's rules from it.
pub trait FrameHost {
    /// Surface size in physical pixels.
    fn size(&self) -> (u32, u32);
    fn scale(&self) -> f32;
    fn pointer(&self) -> Option<Point>;
    /// Whether the compositor has opened a frame window (a frame callback arrived).
    fn can_draw(&self) -> bool;
    /// Block until some event arrives or `timeout` passes; true when events are waiting.
    /// The engine's own deadlines (the caret's blink) ride on this.
    fn wait_until(&mut self, timeout: Option<Duration>) -> bool;
    /// Block until some event arrives.
    fn wait(&mut self) {
        let _ = self.wait_until(None);
    }
    /// Block until the compositor's frame callback arrives.
    fn wait_for_frame(&mut self);
    fn should_close(&self) -> bool;
    /// Events since the last call, in arrival order.
    fn take_events(&mut self) -> Vec<Event>;
    /// A change the app made outside `view`, which arrives without an `Event`.
    fn take_silent_change(&mut self) -> bool;
    /// Apply pointer state even when no scene can be presented this turn.
    fn set_cursor(&mut self, _shape: ui_core::CursorShape) {}
    /// Apply the complete cursor request; hosts without image support keep the named shape.
    fn set_cursor_icon(&mut self, cursor: ui_core::CursorIcon) {
        self.set_cursor(cursor.shape_or_default());
    }
    /// Publish text-input state independently of scene permission.
    fn set_ime(&mut self, _state: crate::present::ImeState) {}
    /// Accept clipboard work; copies must outlive this window when handed to the process.
    fn clipboard(&mut self, command: ClipboardCommand);
    /// Attempt a relative pointer step; true only when the host accepts it.
    fn nudge_pointer(&mut self, dx: f32, dy: f32) -> bool;
    /// Mark this surface for closure without destroying its pending process output.
    fn request_close(&mut self);
}

/// What this turn should do; the driver has already slept or waited when it returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// Nothing an event could change: the driver slept.
    Idle,
    /// A frame is wanted, but the compositor has not opened the window yet.
    Waiting,
    /// Build and present now.
    Draw { pointer: Option<Point> },
}

/// How long a looping host waits for a missing frame callback before waking anyway.
const FRAME_WAIT_CAP: Duration = Duration::from_millis(500);

/// Owns the loop's state: demand, pacing and the last surface size.
///
/// The states mirror GPUI's platform `FrameLoop`: a frame is wanted (`Ticking`), then the
/// loop waits for the callback (`AwaitingCallback`), then it draws again.
pub struct Driver {
    /// Skip blocking pacing; backend readiness still owns production permission.
    uncapped: bool,
    /// A frame was wanted on an earlier turn and has not been drawn yet.
    pending: bool,
    last_size: Option<(u32, u32)>,
    waited: Duration,
    waited_n: u32,
    last_wait: Duration,
    /// When the loop must wake with nothing arriving; the engine's own deadlines.
    wake_at: Option<Instant>,
    /// Events taken from the host this turn, kept for the caller's diagnostics.
    events: Vec<Event>,
    pointer_moves: Vec<Point>,
}

impl Default for Driver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver {
    pub(crate) fn flush_runtime(runtime: &mut impl FrameRuntime, host: &mut dyn FrameHost) {
        let (operations, cursor) = runtime.take_host_output().into_parts();
        if let Some(cursor) = cursor {
            host.set_cursor_icon(cursor);
        }
        if !host.should_close()
            && let Some(state) = runtime.input_method_state()
        {
            host.set_ime(state);
        }
        for operation in operations {
            if host.should_close() {
                log::warn!("ui-platform: host operation discarded after surface closure");
                continue;
            }
            match operation {
                HostOperation::Clipboard(command) => host.clipboard(command),
                HostOperation::NudgePointer { dx, dy } => {
                    if host.nudge_pointer(dx, dy) {
                        runtime.request_frame();
                    }
                }
                HostOperation::RequestClose => host.request_close(),
            }
        }
    }

    pub fn new() -> Self {
        Self {
            uncapped: false,
            pending: false,
            last_size: None,
            waited: Duration::ZERO,
            waited_n: 0,
            last_wait: Duration::ZERO,
            wake_at: None,
            events: Vec::new(),
            pointer_moves: Vec::new(),
        }
    }

    /// Events taken from the host on the last turn, including movement awaiting delivery.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Skip blocking pacing for scripted stress drivers without bypassing native readiness.
    pub fn uncapped(mut self, on: bool) -> Self {
        self.uncapped = on;
        self
    }

    /// Time spent waiting for frame callbacks, and how many waits that was.
    pub fn wait_stats(&self) -> (Duration, u32) {
        (self.waited, self.waited_n)
    }

    /// How long the last `step` waited for a frame callback; a long one means a stalled
    /// output. The deadline that ends such a wait belongs to the window, not the caller.
    pub fn last_wait(&self) -> Duration {
        self.last_wait
    }

    /// After a drawn frame: wait for the compositor's callback, so the next turn starts
    /// inside a fresh frame window. Skipped while uncapped.
    pub fn pace(&mut self, host: &mut dyn FrameHost) {
        if self.uncapped || host.should_close() {
            return;
        }
        let started = Instant::now();
        host.wait_for_frame();
        self.last_wait = started.elapsed();
        self.waited += self.last_wait;
        self.waited_n += 1;
    }

    /// When a looping host must call `decide` again even with nothing arriving.
    ///
    /// The engine's own deadlines, plus the cap that keeps a missing frame callback from
    /// holding the loop for good. A callback that does arrive wakes the connection sooner.
    pub fn deadline(&self) -> Option<Instant> {
        self.wake_at
    }

    /// Take this turn's events and fold everything that wants a frame into `pending`.
    ///
    /// A resized surface counts as demand even with no event: layout still has to run.
    fn intake(&mut self, lp: &mut impl FrameRuntime, host: &mut dyn FrameHost) -> bool {
        let started = std::env::var_os("UI_FRAME_TRACE")
            .is_some()
            .then(Instant::now);
        self.events = host.take_events();
        for event in &self.events {
            if let Event::PointerMoved { pos } = event {
                if !lp.pointer_move_boundary(*pos) {
                    self.pointer_moves.push(*pos);
                    continue;
                }
                Self::flush_pointer_moves(lp, &mut self.pointer_moves);
            } else {
                Self::flush_pointer_moves(lp, &mut self.pointer_moves);
            }
            lp.dispatch(event.clone());
        }
        if self.uncapped || host.can_draw() {
            Self::flush_pointer_moves(lp, &mut self.pointer_moves);
        }
        Self::flush_runtime(lp, host);
        if let Some(started) = started
            && !self.events.is_empty()
        {
            eprintln!(
                "[intake] events={} elapsed={:.3}ms",
                self.events.len(),
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
        let size = host.size();
        let dispatched = lp.take_dispatched();
        let silent_change = host.take_silent_change();
        self.pending |= !self.pointer_moves.is_empty()
            || dispatched
            || silent_change
            || lp.is_animating()
            || self.last_size != Some(size);
        self.pending
    }

    fn flush_pointer_moves(runtime: &mut impl FrameRuntime, positions: &mut Vec<Point>) {
        if !positions.is_empty() {
            runtime.dispatch_pointer_moves(positions);
            positions.clear();
        }
    }

    /// Draw now: backend readiness and frame demand are both satisfied.
    fn draw(
        &mut self,
        lp: &mut impl FrameRuntime,
        host: &mut dyn FrameHost,
        size: (u32, u32),
    ) -> Turn {
        self.pending = false;
        self.last_size = Some(size);
        // The app no longer reads the window's scale: it is layout input, so the driver sets it.
        lp.set_scale(host.scale());
        Turn::Draw {
            pointer: host.pointer(),
        }
    }

    /// Decide without waiting; the caller's loop owns the sleep.
    ///
    /// `Turn::Idle` means "wake me at [`deadline`](Self::deadline)"; `Turn::Waiting` means
    /// the compositor owes a frame callback. A frame window that opened while waiting is
    /// itself demand: the callback is an event the host never sees as one.
    pub(crate) fn decide_runtime(
        &mut self,
        lp: &mut impl FrameRuntime,
        host: &mut dyn FrameHost,
    ) -> Turn {
        let now = Instant::now();
        let fired = self.wake_at.is_some_and(|at| at <= now);
        self.wake_at = None;
        if host.should_close() {
            return Turn::Idle;
        }
        let pending = self.intake(lp, host);
        if host.should_close() {
            return Turn::Idle;
        }
        if !pending {
            if !fired {
                match lp.next_wake() {
                    Some(delay) if delay.is_zero() => {}
                    Some(delay) => {
                        self.wake_at = Some(now + delay);
                        return Turn::Idle;
                    }
                    None => return Turn::Idle,
                }
            }
            // Nothing arrived and the engine's own deadline did: the caret's toggle is
            // the demand. Without this the deadline would swallow it until input.
            self.pending = true;
        }
        let size = host.size();
        if !host.can_draw() {
            // `pending` survives the turn: the callback is the demand, and it is not an
            // event any host reports.
            self.wake_at = Some(now + FRAME_WAIT_CAP);
            return Turn::Waiting;
        }
        self.draw(lp, host, size)
    }

    /// Intake events, decide, and sleep or wait as the decision requires.
    ///
    /// The blocking form, for a caller that drives one surface itself (scripted probes,
    /// tests). A host loop uses [`decide`](Self::decide) and waits once for everything.
    pub(crate) fn step_runtime(
        &mut self,
        lp: &mut impl FrameRuntime,
        host: &mut dyn FrameHost,
    ) -> Turn {
        self.last_wait = Duration::ZERO;
        self.wake_at = None;
        if host.should_close() {
            return Turn::Idle;
        }
        // Consumed once: a turn that waits for the callback must still draw afterwards.
        let pending = self.intake(lp, host);
        if host.should_close() {
            return Turn::Idle;
        }
        if !pending {
            let wake = lp.next_wake();
            if host.wait_until(wake) || wake.is_none() {
                // An event arrived (the next turn dispatches it), or nothing is timed to
                // happen on its own.
                return Turn::Idle;
            }
            // Nothing arrived, and the engine's own deadline did: the caret's toggle is
            // the demand. Without this the wait would swallow it until unrelated input.
            self.pending = true;
        }
        if !host.can_draw() {
            let started = Instant::now();
            host.wait_for_frame();
            self.last_wait = started.elapsed();
            self.waited += self.last_wait;
            self.waited_n += 1;
            // Drawing in this turn keeps the gap between the callback and the commit as
            // short as the frame itself; a second turn costs a missed vblank.
            if !host.can_draw() {
                return Turn::Waiting;
            }
        }
        Self::flush_pointer_moves(lp, &mut self.pointer_moves);
        Self::flush_runtime(lp, host);
        let size = host.size();
        self.draw(lp, host, size)
    }
}

#[cfg(test)]
mod tests {
    use super::FrameRuntime;
    use super::{Driver, FrameHost};
    use crate::frame_clock::FrameClock;
    use crate::retained_runtime::RetainedRuntime;
    use crate::surface::SurfaceHost;
    use crate::template_frame::TemplateFrame;
    use crate::view::{App, AppLoop};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use ui_core::view::View;
    use ui_core::{CursorShape, Event, Point, SignalStore};
    use ui_core::{NodeElement, ParentElement, Styled};

    #[derive(Default)]
    struct Host {
        events: Vec<Event>,
        cursors: Vec<CursorShape>,
        operations: Vec<&'static str>,
        closed: bool,
        drawable: bool,
        ime: Option<crate::present::ImeState>,
    }

    impl FrameHost for Host {
        fn size(&self) -> (u32, u32) {
            (200, 100)
        }
        fn scale(&self) -> f32 {
            1.0
        }
        fn pointer(&self) -> Option<Point> {
            None
        }
        fn can_draw(&self) -> bool {
            self.drawable
        }
        fn wait_until(&mut self, _: Option<Duration>) -> bool {
            panic!("nonblocking output delivery must not wait")
        }
        fn wait_for_frame(&mut self) {
            panic!("cursor output must not wait for a frame callback")
        }
        fn should_close(&self) -> bool {
            self.closed
        }
        fn take_events(&mut self) -> Vec<Event> {
            std::mem::take(&mut self.events)
        }
        fn take_silent_change(&mut self) -> bool {
            false
        }
        fn set_cursor(&mut self, shape: CursorShape) {
            self.cursors.push(shape);
        }
        fn set_ime(&mut self, state: crate::present::ImeState) {
            self.ime = Some(state);
        }
        fn clipboard(&mut self, command: crate::clipboard::ClipboardCommand) {
            match command {
                crate::clipboard::ClipboardCommand::Copy {
                    content: crate::clipboard::ClipboardContent::Text(text),
                    ..
                } => self.operations.push(match text.as_str() {
                    "first" => "first",
                    "second" => "second",
                    _ => panic!("unexpected copy"),
                }),
                _ => panic!("unexpected clipboard operation"),
            }
        }
        fn nudge_pointer(&mut self, _: f32, _: f32) -> bool {
            self.operations.push("nudge");
            true
        }
        fn request_close(&mut self) {
            self.operations.push("close");
            self.closed = true;
        }
    }

    #[test]
    fn movement_samples_wait_for_a_frame_but_flush_before_ordered_boundaries() {
        #[derive(Default)]
        struct Runtime {
            delivered: Vec<(Event, Vec<Point>)>,
        }

        impl FrameRuntime for Runtime {
            fn dispatch(&mut self, event: Event) -> bool {
                self.delivered.push((event, Vec::new()));
                true
            }
            fn pointer_move_boundary(&self, position: Point) -> bool {
                position.x >= 100.0
            }
            fn dispatch_pointer_moves(&mut self, positions: &[Point]) -> bool {
                if let Some(position) = positions.last() {
                    self.delivered
                        .push((Event::PointerMoved { pos: *position }, positions.to_vec()));
                }
                true
            }
            fn take_host_output(&mut self) -> crate::host_output::HostOutput {
                Default::default()
            }
            fn request_frame(&mut self) {}
            fn take_dispatched(&mut self) -> bool {
                false
            }
            fn is_animating(&self) -> bool {
                false
            }
            fn next_wake(&self) -> Option<Duration> {
                None
            }
            fn set_scale(&mut self, _: f32) {}
        }

        let first = Point::new(10.0, 5.0);
        let second = Point::new(20.0, 5.0);
        let boundary = Point::new(100.0, 5.0);
        let mut driver = Driver::new();
        driver.last_size = Some((200, 100));
        let mut runtime = Runtime::default();
        let mut host = Host {
            events: vec![Event::PointerMoved { pos: first }],
            ..Default::default()
        };
        driver.intake(&mut runtime, &mut host);
        assert!(
            runtime.delivered.is_empty(),
            "moves wait for frame permission"
        );
        host.events.push(Event::PointerMoved { pos: second });
        host.drawable = true;
        driver.intake(&mut runtime, &mut host);
        assert_eq!(
            runtime.delivered,
            [(Event::PointerMoved { pos: second }, vec![first, second])]
        );
        runtime.delivered.clear();
        host.drawable = false;
        let release = Event::PointerReleased {
            pos: second,
            button: ui_core::PointerButton::Primary,
        };
        host.events = vec![
            Event::PointerMoved { pos: first },
            Event::PointerMoved { pos: second },
            Event::Modifiers(ui_core::Modifiers::NONE),
            Event::PointerMoved { pos: first },
            Event::PointerMoved { pos: boundary },
            Event::PointerMoved { pos: second },
            release.clone(),
        ];
        driver.intake(&mut runtime, &mut host);
        assert_eq!(
            runtime.delivered,
            [
                (Event::PointerMoved { pos: second }, vec![first, second]),
                (Event::Modifiers(ui_core::Modifiers::NONE), vec![]),
                (Event::PointerMoved { pos: first }, vec![first]),
                (Event::PointerMoved { pos: boundary }, vec![]),
                (Event::PointerMoved { pos: second }, vec![second]),
                (release, vec![]),
            ]
        );
    }

    #[test]
    fn retained_cursor_is_published_without_frame_permission_or_pixel_demand() {
        fn content(_: &mut ui_core::Cx<'_>) -> View {
            View::row()
                .width(200.0)
                .height(100.0)
                .child(
                    View::text("text")
                        .width(80.0)
                        .height(100.0)
                        .cursor(CursorShape::Text),
                )
                .child(
                    View::text("move")
                        .width(80.0)
                        .height(100.0)
                        .cursor(CursorShape::Move),
                )
                .into()
        }

        let mut runtime = RetainedRuntime::new(
            TemplateFrame::new(
                SurfaceHost::new(),
                Rc::new(RefCell::new(SignalStore::new())),
            ),
            FrameClock::scripted(vec![0.0]),
            0.0,
            0,
        );
        let lane = runtime.frame_mut();
        lane.build((200, 100), 1.0, 0.0, 0.0, None, content);
        let initial = Point::new(190.0, 10.0);
        lane.handle(&Event::PointerMoved { pos: initial });
        lane.build((200, 100), 1.0, 0.0, 0.0, Some(initial), content);
        let mut driver = Driver::new();
        driver.last_size = Some((200, 100));
        let mut host = Host::default();
        for (event, expected) in [
            (
                Event::PointerMoved {
                    pos: Point::new(10.0, 10.0),
                },
                CursorShape::Text,
            ),
            (
                Event::PointerMoved {
                    pos: Point::new(110.0, 10.0),
                },
                CursorShape::Move,
            ),
            (Event::PointerMoved { pos: initial }, CursorShape::Arrow),
        ] {
            host.events.push(event);
            assert!(!host.can_draw());
            assert!(!driver.intake(&mut runtime, &mut host));
            assert_eq!(host.cursors.pop(), Some(expected));
            assert!(!driver.intake(&mut runtime, &mut host));
            assert!(host.cursors.is_empty());
        }
        runtime.request_frame();
        assert_eq!(
            driver.decide_runtime(&mut runtime, &mut host),
            super::Turn::Waiting
        );
        host.drawable = true;
        assert!(matches!(
            driver.decide_runtime(&mut runtime, &mut host),
            super::Turn::Draw { .. }
        ));
        runtime.build((200, 100), 1.0, None, Some(0.0), content);
        assert!(!runtime.frame_due());
        assert_eq!(
            driver.decide_runtime(&mut runtime, &mut host),
            super::Turn::Idle
        );
        runtime.build((200, 100), 1.0, None, Some(0.0), |cx| {
            cx.request_focus(ui_core::Id::str("paced-editor"));
            View::text_input()
                .node_id(ui_core::Id::str("paced-editor"))
                .text_value("input")
                .width(100.0)
                .height(40.0)
                .into()
        });
        host.drawable = false;
        driver.uncapped = true;
        runtime.request_frame();
        assert_eq!(
            driver.decide_runtime(&mut runtime, &mut host),
            super::Turn::Waiting,
            "stress pacing must not override native readiness"
        );
        assert!(
            host.ime
                .as_ref()
                .is_some_and(|state| state.enabled && state.cursor.is_some()),
            "IME output must not wait for scene permission"
        );
    }

    #[test]
    fn pending_host_work_survives_builds_and_is_delivered_before_the_scene_gate() {
        struct OutputApp(usize);

        impl App for OutputApp {
            fn view(&mut self, _: &mut ui_core::Cx<'_>) -> Box<dyn crate::Element> {
                panic!("retained builds must not enter the compatibility element path")
            }

            fn root(&mut self, cx: &mut ui_core::Cx<'_>) -> crate::Root {
                if self.0 == 0 {
                    cx.copy_text("first");
                    cx.reborrow().nudge_pointer(2.0, 3.0);
                    cx.copy_text("second");
                } else {
                    cx.close_window();
                    cx.copy_text("discarded");
                }
                self.0 += 1;
                crate::Root::View(View::empty())
            }
        }

        let mut runtime = AppLoop::new(OutputApp(0));
        runtime.enable_template(Rc::new(RefCell::new(SignalStore::new())));
        runtime.build_with_dt((200, 100), None, 0.0);
        runtime.build_with_dt((200, 100), None, 0.0);
        let mut driver = Driver::new();
        driver.last_size = Some((200, 100));
        let mut host = Host::default();

        assert!(!host.can_draw());
        assert!(driver.intake(&mut runtime, &mut host));
        assert_eq!(host.operations, ["first", "nudge", "second", "close"]);
        assert!(host.closed);
        Driver::flush_output(&mut runtime, &mut host);
        assert_eq!(host.operations, ["first", "nudge", "second", "close"]);
    }
}
