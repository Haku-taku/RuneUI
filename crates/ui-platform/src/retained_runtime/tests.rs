use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::present::{CanvasFrame, OffscreenTarget, PresentStats};
use crate::surface::SurfaceHost;
use crate::text_pass::TextPass;
use ui_core::render::draw::DrawList;
use ui_core::{Color, CursorShape, Damage, SignalStore};
use ui_core::{NodeElement, Styled};

#[derive(Default)]
struct Target {
    gate: crate::present::FrameGate,
    blocked: bool,
    pending: bool,
    fail: bool,
    cursors: Vec<CursorShape>,
    commits: usize,
    ime: Vec<crate::present::ImeState>,
}

impl SceneTarget for Target {
    fn acquire_frame(&mut self) -> Option<crate::present::FramePermit> {
        self.gate.acquire(!self.blocked)
    }
    fn size(&self) -> (u32, u32) {
        (80, 40)
    }

    fn present_scene(
        &mut self,
        _: &DrawList,
        _: &TextPass,
        _: &Damage,
        _: &[CanvasFrame],
    ) -> Result<PresentStats, String> {
        if self.fail {
            return Err(String::from("injected presentation failure"));
        }
        self.commits += 1;
        self.pending = false;
        Ok(PresentStats::default())
    }

    fn set_cursor(&mut self, cursor: CursorShape) {
        self.cursors.push(cursor);
    }

    fn set_ime(&mut self, state: crate::present::ImeState) {
        self.ime.push(state);
    }

    fn commit_pending(&self) -> bool {
        self.pending
    }
}

#[test]
fn build_writes_wait_for_the_next_transaction_without_a_task_completion() {
    use ui_core::input::handlers::EventKind;
    use ui_core::{Interactive, PointerButton};

    let frame = TemplateFrame::new(SurfaceHost::new(), SignalStore::shared());
    let value = ui_core::Signal::new(frame.signals(), ui_core::Id::str("follow-up"), || 0);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = RetainedRuntime::new(frame, FrameClock::scripted(vec![0.0]), 0.0, 0);
    let view = |_: &mut Cx<'_>| {
        let current = value.get();
        if current == 1 {
            value.set(2);
        }
        let value = value.clone();
        let observed = Rc::clone(&observed);
        ui_core::div()
            .width(80.0)
            .height(40.0)
            .background(Color::WHITE)
            .on(EventKind::Click, move |_| {
                observed.borrow_mut().push(current);
                if current == 0 {
                    value.set(1);
                }
            })
            .into()
    };
    runtime
        .frame_scene(&mut Target::default(), 1.0, None, view)
        .unwrap();
    let painted = runtime.frame.surface().resolved().ops.len();
    runtime.frame.surface_mut().paint(|list, _| list.clear());
    let press = ui_core::Event::PointerPressed {
        pos: Point::new(10.0, 10.0),
        button: PointerButton::Primary,
    };
    let release = ui_core::Event::PointerReleased {
        pos: Point::new(10.0, 10.0),
        button: PointerButton::Primary,
    };
    runtime.dispatch_with(press.clone(), view);
    let before = runtime.builds;
    runtime.dispatch_with(release.clone(), view);
    assert!(painted > 0);
    let mut painted_after = false;
    runtime
        .frame
        .surface_mut()
        .paint(|list, _| painted_after = !list.ops.is_empty());
    assert!(!painted_after, "input settlement must not paint");
    assert_eq!(
        runtime.builds - before,
        1,
        "one input owns one commit without task work"
    );
    assert!(
        runtime.frame.has_pending_build(),
        "build writes remain pending"
    );
    let mut blocked = Target {
        blocked: true,
        ..Default::default()
    };
    assert!(
        runtime
            .frame_scene(&mut blocked, 1.0, None, |_| panic!(
                "a closed target must not build"
            ))
            .unwrap()
            .presented
            .is_none()
    );
    assert!(runtime.frame.scene_pending());
    runtime
        .frame
        .surface_mut()
        .paint(|list, _| assert!(list.ops.is_empty(), "a closed target must not paint"));
    runtime.dispatch_with(press, view);
    runtime.dispatch_with(release, view);
    assert_eq!(
        &*observed.borrow(),
        &[0, 2],
        "dependent input sees the follow-up"
    );
}

#[test]
fn event_tasks_await_clipboard_after_dispatch_and_commit_before_dependent_input() {
    use ui_core::input::handlers::EventKind;
    use ui_core::{Interactive, ParentElement, PointerButton};

    let mut tasks = ui_core::tasks::TaskDriver::new(|| {});
    let mut frame = TemplateFrame::new(SurfaceHost::new(), SignalStore::shared());
    frame.attach_tasks(tasks.scope());
    let value = ui_core::Signal::new(frame.signals(), ui_core::Id::str("async-result"), || false);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let phases = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = RetainedRuntime::new(frame, FrameClock::scripted(vec![0.0]), 0.0, 0);
    runtime.attach_task_poll(tasks.poller());
    let view = |_: &mut Cx<'_>| {
        let completed = value.get();
        let value = value.clone();
        let observed = Rc::clone(&observed);
        let phases = Rc::clone(&phases);
        ui_core::div()
            .width(80.0)
            .height(40.0)
            .child(
                ui_core::div()
                    .width(80.0)
                    .height(40.0)
                    .on(EventKind::Click, move |event| {
                        observed.borrow_mut().push(completed);
                        if observed.borrow().len() == 1 {
                            let read = event.read_clipboard_text();
                            let value = value.clone();
                            let polling = Rc::clone(&phases);
                            phases.borrow_mut().push("handler");
                            drop(
                                event
                                    .tasks()
                                    .spawn(async move {
                                        polling.borrow_mut().push("poll");
                                        assert_eq!(read.await, Ok(Some("completion".into())));
                                        value.set(true);
                                    })
                                    .unwrap(),
                            );
                            assert_eq!(&*phases.borrow(), &["handler"]);
                        }
                    }),
            )
            .into()
    };
    runtime
        .frame_scene(&mut Target::default(), 1.0, None, view)
        .unwrap();
    for event in [
        ui_core::Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        ui_core::Event::PointerReleased {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
    ] {
        runtime.dispatch_with(event, view);
    }
    assert_eq!(&*phases.borrow(), &["handler", "poll"]);
    let request = match runtime.frame_mut().take_copies().pop().unwrap() {
        crate::clipboard::ClipboardCommand::ReadText { request } => request,
        command => panic!("unexpected command {command:?}"),
    };
    runtime.dispatch_with(
        ui_core::Event::ClipboardRead {
            request,
            result: Ok(Some("completion".into())),
        },
        view,
    );
    assert!(value.get());
    assert!(
        !runtime.frame().has_pending_build(),
        "task writes must be committed after polling"
    );
    value.set(false);
    for event in [
        ui_core::Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        ui_core::Event::PointerReleased {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
    ] {
        runtime.dispatch_with(event, view);
    }
    value.set(true);
    for event in [
        ui_core::Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        ui_core::Event::PointerReleased {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
    ] {
        runtime.dispatch_with(event, view);
    }
    assert_eq!(&*observed.borrow(), &[false, false, true]);
    let before = runtime.builds;
    let mut target = Target {
        pending: true,
        ..Default::default()
    };
    runtime
        .frame_scene(&mut target, 1.0, runtime.pointer, view)
        .unwrap();
    assert_eq!(
        runtime.builds, before,
        "settled input must not repeat declaration and layout at presentation"
    );
    assert_eq!(target.commits, 1);
    let reservation = target.acquire_frame().unwrap();
    assert!(
        runtime
            .frame_scene(&mut target, 1.0, None, |_| panic!(
                "a reserved target must not build"
            ))
            .unwrap()
            .presented
            .is_none()
    );
    drop(reservation);
    assert!(
        target.acquire_frame().is_some(),
        "dropping an unused reservation releases the target"
    );
    tasks.close();
}

#[test]
fn skipped_and_surface_only_frames_close_on_the_same_clock_as_cpu_frames() {
    let frame = TemplateFrame::new(
        SurfaceHost::new(),
        Rc::new(RefCell::new(SignalStore::new())),
    );
    let mut runtime =
        RetainedRuntime::new(frame, FrameClock::scripted(vec![0.2, 0.21, 0.22]), 0.0, 0);
    let mut target = Target::default();
    let samples = RefCell::new(Vec::new());
    let view = |cx: &mut Cx<'_>| {
        samples
            .borrow_mut()
            .push((cx.clock(), cx.dt(), cx.width(), cx.height(), cx.scale()));
        View::column().fill().background(Color::WHITE).into()
    };

    let first = runtime.frame_scene(&mut target, 2.0, None, view).unwrap();
    assert!(first.presented.is_some());
    assert_eq!(runtime.frame().frame_number(), 1);

    let still = runtime.frame_scene(&mut target, 2.0, None, view).unwrap();
    assert!(still.outcome.damage.is_none());
    assert!(still.presented.is_none());
    assert_eq!(runtime.frame().frame_number(), 2);

    target.pending = true;
    let surface_only = runtime.frame_scene(&mut target, 2.0, None, view).unwrap();
    assert!(surface_only.outcome.damage.is_none());
    assert!(surface_only.presented.is_some());
    assert_eq!(target.commits, 2);
    assert_eq!(target.cursors, [CursorShape::Arrow; 3]);
    assert_eq!(runtime.frame().frame_number(), 3);

    let mut cpu = OffscreenTarget::new(100, 60);
    let (outcome, presented) = runtime.present_cpu(&mut cpu, 2.0, None, Some(0.125), view);
    presented.unwrap();
    assert!(!outcome.damage.is_none());
    assert_eq!(runtime.frame_number(), 4);
    assert_eq!(runtime.frame().frame_number(), 4);
    let samples = samples.into_inner();
    let expected = [(0.2, 0.05), (0.21, 0.01), (0.22, 0.01), (0.345, 0.125)];
    assert_eq!(samples.len(), expected.len());
    for (index, ((now, step, width, height, scale), (expected_now, expected_step))) in
        samples.into_iter().zip(expected).enumerate()
    {
        assert!((now - expected_now).abs() < 1e-6);
        assert!((step - expected_step).abs() < 1e-6);
        assert_eq!(
            (width, height),
            if index == 3 { (50, 30) } else { (40, 20) }
        );
        assert_eq!(scale, 2.0);
    }
    let field = |cx: &mut Cx<'_>| {
        cx.request_focus(ui_core::Id::str("editor"));
        View::text_input()
            .node_id(ui_core::Id::str("editor"))
            .text_value("edit")
            .width(30.0)
            .height(15.0)
            .into()
    };
    runtime.frame_scene(&mut target, 2.0, None, field).unwrap();
    assert!(target.ime.last().unwrap().enabled);
    let count = target.ime.len();
    let still = runtime.frame_scene(&mut target, 2.0, None, field).unwrap();
    assert!(still.outcome.damage.is_none());
    assert!(still.presented.is_none());
    assert_eq!(
        target.ime.len(),
        count + 1,
        "IME state is published before the no-damage return"
    );
    assert!(target.ime.last().unwrap().enabled);

    let frame = TemplateFrame::new(
        SurfaceHost::new(),
        Rc::new(RefCell::new(SignalStore::new())),
    );
    let mut runtime = RetainedRuntime::new(frame, FrameClock::scripted(vec![1.0; 8]), 1.0, 0);
    let mut target = Target::default();
    let background = |color| move |_: &mut Cx<'_>| View::column().fill().background(color).into();
    runtime
        .frame_scene(&mut target, 1.0, None, background(Color::WHITE))
        .unwrap();
    runtime.build((80, 40), 1.0, None, None, background(Color::BLACK));
    let pending = runtime.build((80, 40), 1.0, None, None, background(Color::BLACK));
    assert!(
        !pending.damage.is_none(),
        "an unpresented change survives a subsequent unchanged commit"
    );
    target.fail = true;
    assert!(
        runtime
            .frame_scene(&mut target, 1.0, None, background(Color::BLACK))
            .is_err()
    );
    target.fail = false;
    let retry = runtime
        .frame_scene(&mut target, 1.0, None, background(Color::BLACK))
        .unwrap();
    assert!(
        retry.presented.is_some(),
        "a failed presentation retains its damage"
    );
    let still = runtime
        .frame_scene(&mut target, 1.0, None, background(Color::BLACK))
        .unwrap();
    assert!(
        still.presented.is_none(),
        "only a successful presentation clears damage"
    );
}
