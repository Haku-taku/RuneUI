use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

use super::*;
use crate::WindowId;
use crate::app::{AppCtx, AppOptions, Root, WindowCtx, WindowOptions};
use crate::present::{CanvasFrame, PresentStats, SceneTarget};
use crate::text_pass::TextPass;
use ui_core::{Color, Damage, Id, Signal, Styled};

struct NativeWake(AtomicBool);

impl Waker for NativeWake {
    fn wake(&self) {
        self.0.store(true, Ordering::Release);
    }
}

struct IdleBackend {
    wake: Arc<NativeWake>,
    completion: Arc<Mutex<Option<std::task::Waker>>>,
    ready: Arc<AtomicBool>,
    waits: Rc<Cell<usize>>,
    turns: Rc<Cell<usize>>,
    rendered: Rc<RefCell<Vec<(WindowId, Option<bool>)>>>,
    retired: Rc<RefCell<Vec<ui_core::TaskScope>>>,
    applied: Rc<Cell<bool>>,
}

impl Backend for IdleBackend {
    fn open(
        &mut self,
        spec: SurfaceSpec,
        _: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        if spec.name == "cancelled" {
            return Err("injected window-open failure".into());
        }
        Ok(Box::new(IdleSurface {
            applied: Rc::clone(&self.applied),
        }))
    }

    fn serve_clipboard(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn set_clipboard_copy(&mut self, _: ClipboardCopy) -> bool {
        false
    }
    fn flush(&mut self) {
        self.turns.set(self.turns.get() + 1);
        assert!(
            self.turns.get() < 12,
            "ready tasks must not spin without polling"
        );
    }

    fn waker(&mut self) -> Option<Arc<dyn Waker>> {
        Some(self.wake.clone())
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        let count = self.waits.get();
        self.waits.set(count + 1);
        assert!(
            self.completion.lock().unwrap().is_some(),
            "launch task was never polled"
        );
        assert!(
            count < 4,
            "idle task completion never reached a subscribed view"
        );
        assert!(
            timeout.is_none(),
            "there is no timer, input, animation or theme watcher"
        );
        if count == 0 {
            self.wake.0.store(false, Ordering::Release);
            let completion = Arc::clone(&self.completion);
            let ready = Arc::clone(&self.ready);
            let wake = Arc::clone(&self.wake);
            std::thread::spawn(move || {
                ready.store(true, Ordering::Release);
                completion.lock().unwrap().take().unwrap().wake();
                assert!(
                    wake.0.load(Ordering::Acquire),
                    "enqueue must interrupt native wait"
                );
            })
            .join()
            .unwrap();
        }
        Ok(())
    }

    fn should_quit(&self) -> bool {
        self.rendered
            .borrow()
            .iter()
            .filter(|(_, value)| *value == Some(true))
            .count()
            == 2
            && self.applied.get()
    }
}

impl Drop for IdleBackend {
    fn drop(&mut self) {
        for scope in self.retired.borrow().iter() {
            assert!(matches!(
                scope.spawn(async {}),
                Err(ui_core::SpawnError::OwnerClosed)
            ));
        }
    }
}

struct IdleSurface {
    applied: Rc<Cell<bool>>,
}

impl SurfaceHandle for IdleSurface {
    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String> {
        if engine.frame_due() {
            engine.frame_scene(self, None)?;
            Ok(SurfaceStep { drew: true })
        } else {
            Ok(SurfaceStep::default())
        }
    }

    fn next_deadline(&self, _: &Engine) -> Option<Instant> {
        None
    }
    fn is_closed(&self) -> bool {
        false
    }
    fn take_copies(&mut self, _: &mut Engine) -> Vec<ClipboardCopy> {
        Vec::new()
    }

    fn set_title(&mut self, title: &str) {
        assert_eq!(title, "completion");
        self.applied.set(true);
    }
}

impl SceneTarget for IdleSurface {
    fn acquire_frame(&mut self) -> Option<crate::present::FramePermit> {
        Some(crate::present::FramePermit::offscreen())
    }
    fn size(&self) -> (u32, u32) {
        (80, 40)
    }
    fn present_scene(
        &mut self,
        _: &ui_core::DrawList,
        _: &TextPass,
        _: &Damage,
        _: &[CanvasFrame],
    ) -> Result<PresentStats, String> {
        Ok(PresentStats::default())
    }
}

struct IdleApp {
    value: Signal<bool>,
    rendered: Rc<RefCell<Vec<(WindowId, Option<bool>)>>>,
    retired: Rc<RefCell<Vec<ui_core::TaskScope>>>,
    first_window: crate::app::WindowHandle,
    second_window: crate::app::WindowHandle,
    window_work: Rc<Cell<usize>>,
    pending_drop: Rc<Cell<bool>>,
}

impl crate::app::App for IdleApp {
    fn view(&mut self, window: &mut WindowCtx, cx: &mut ui_core::Cx<'_>) -> Root {
        self.retired.borrow_mut().push(window.tasks());
        self.retired.borrow_mut().push(cx.tasks());
        assert_eq!(
            self.window_work.get(),
            1,
            "only the live window's task may poll"
        );
        assert!(
            self.pending_drop.get(),
            "cancelled work must be destroyed on the UI thread"
        );
        if window.id() != self.first_window.id() && window.id() != self.second_window.id() {
            self.rendered.borrow_mut().push((window.id(), None));
            return Root::view(ui_core::div());
        }
        let value = self.value.get();
        self.rendered.borrow_mut().push((window.id(), Some(value)));
        Root::view(ui_core::div().fill().background(if value {
            Color::WHITE
        } else {
            Color::BLACK
        }))
    }

    fn quit(&mut self, cx: &mut AppCtx) {
        assert!(matches!(
            cx.tasks().spawn(async {}),
            Err(ui_core::SpawnError::OwnerClosed)
        ));
        assert!(matches!(
            self.first_window.tasks().spawn(async {}),
            Err(ui_core::SpawnError::OwnerClosed)
        ));
    }
}

struct PendingDrop(Rc<Cell<bool>>);

impl Drop for PendingDrop {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[test]
fn idle_native_wake_polls_local_work_and_rebuilds_only_signal_subscribers() {
    let completion = Arc::new(Mutex::new(None::<std::task::Waker>));
    let ready = Arc::new(AtomicBool::new(false));
    let waits = Rc::new(Cell::new(0));
    let rendered = Rc::new(RefCell::new(Vec::new()));
    let retired = Rc::new(RefCell::new(Vec::new()));
    let backend = IdleBackend {
        wake: Arc::new(NativeWake(AtomicBool::new(false))),
        completion: Arc::clone(&completion),
        ready: Arc::clone(&ready),
        waits: Rc::clone(&waits),
        turns: Rc::new(Cell::new(0)),
        rendered: Rc::clone(&rendered),
        retired: Rc::clone(&retired),
        applied: Rc::new(Cell::new(false)),
    };
    let observations = Rc::clone(&rendered);
    let scopes = Rc::clone(&retired);
    let options = AppOptions::new(WindowOptions::window("test", "tasks", (80, 40)).template());
    crate::runner::run(Box::new(backend), options, move |cx: &mut AppCtx| {
        let value = Signal::new(&cx.signals(), Id::str("task-value"), || false);
        let output = value.clone();
        let first_window = cx.window(cx.windows()[0]).unwrap();
        let second_window =
            cx.open_window(WindowOptions::window("test", "reader", (80, 40)).template());
        let _unused = cx.open_window(WindowOptions::window("test", "unused", (80, 40)).template());
        let cancelled_window =
            cx.open_window(WindowOptions::window("test", "cancelled", (80, 40)).template());
        let window_work = Rc::new(Cell::new(0));
        let live = Rc::clone(&window_work);
        drop(
            first_window
                .tasks()
                .spawn(async move {
                    live.set(live.get() + 1);
                })
                .unwrap(),
        );
        let removed = Rc::clone(&window_work);
        let pending_drop = Rc::new(Cell::new(false));
        let guard = PendingDrop(Rc::clone(&pending_drop));
        drop(
            cancelled_window
                .tasks()
                .spawn(async move {
                    let guard = guard;
                    removed.set(removed.get() + 100);
                    drop(guard);
                })
                .unwrap(),
        );
        scopes.borrow_mut().push(cancelled_window.tasks());
        scopes.borrow_mut().push(cx.tasks());
        let task_window = first_window.clone();
        drop(
            cx.tasks()
                .spawn(async move {
                    poll_fn(move |context| {
                        *completion.lock().unwrap() = Some(context.waker().clone());
                        if ready.load(Ordering::Acquire) {
                            Poll::Ready(())
                        } else {
                            Poll::Pending
                        }
                    })
                    .await;
                    output.set(true);
                    task_window.set_title("completion");
                })
                .map_err(|error| error.to_string())?,
        );
        assert!(
            observations.borrow().is_empty(),
            "launch must not poll inline"
        );
        Ok(IdleApp {
            value,
            rendered: observations,
            retired: scopes,
            first_window,
            second_window,
            window_work,
            pending_drop,
        })
    })
    .unwrap();
    let rendered = rendered.borrow();
    let readers: Vec<_> = rendered
        .iter()
        .filter_map(|(id, value)| (*value == Some(false)).then_some(*id))
        .collect();
    assert_eq!(readers.len(), 2);
    for reader in readers {
        assert_eq!(
            rendered
                .iter()
                .filter(|(id, _)| *id == reader)
                .map(|(_, value)| *value)
                .collect::<Vec<_>>(),
            [Some(false), Some(true)]
        );
    }
    assert_eq!(
        rendered.iter().filter(|(_, value)| value.is_none()).count(),
        1
    );
    assert_eq!(waits.get(), 1);
}
