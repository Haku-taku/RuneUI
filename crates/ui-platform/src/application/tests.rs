use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::app::{AppOptions, LanguagePolicy, MotionPolicy, ThemePolicy, WindowId, WindowOptions};
use crate::application::{
    self, AppCx, Application, CloseDecision, WindowHandle, WindowOpen, WindowOpenError,
};
use crate::clipboard::ClipboardCopy;
use crate::driver::FrameRuntime;
use crate::host::{Backend, Engine, PresentationOptions, SurfaceHandle, SurfaceStep};
use crate::present::OffscreenTarget;
use crate::window::SurfaceSpec;
use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::task::{Context, Poll, Wake, Waker};
use ui_core::view::{LanguagePreference, MotionPreference, ThemePreference};
use ui_core::{Color, ParentElement, Styled, TranslationSource};

#[derive(Default)]
struct CountWake(AtomicUsize);

impl Wake for CountWake {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Record {
    initialized: Cell<usize>,
    mounted: Cell<usize>,
    closed: RefCell<Vec<WindowId>>,
    opened: RefCell<Vec<String>>,
    results: RefCell<Vec<WindowOpen>>,
    handle: RefCell<Option<WindowHandle>>,
    waits: Cell<usize>,
    wake: Arc<CountWake>,
}

struct TestBackend(Rc<Record>);

impl Backend for TestBackend {
    fn open(
        &mut self,
        spec: SurfaceSpec,
        _: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        self.0.opened.borrow_mut().push(spec.name.clone());
        if spec.name == "failure" {
            return Err("injected native creation failure".into());
        }
        if spec.name == "late-cancel" {
            self.0.results.borrow().last().unwrap().cancel();
        }
        Ok(Box::new(TestSurface {
            closed: false,
            hidden: spec.name == "hidden" || spec.name == "late-cancel",
            record: Rc::clone(&self.0),
        }))
    }
    fn set_clipboard_copy(&mut self, _: ClipboardCopy) -> bool {
        false
    }
    fn serve_clipboard(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn flush(&mut self) {}
    fn wait(&mut self, _: Option<Duration>) -> Result<(), String> {
        self.0.waits.set(self.0.waits.get() + 1);
        Ok(())
    }
    fn should_quit(&self) -> bool {
        self.0.waits.get() >= 3
    }
}

struct TestSurface {
    closed: bool,
    hidden: bool,
    record: Rc<Record>,
}

impl SurfaceHandle for TestSurface {
    fn next_deadline(&self, _: &Engine) -> Option<std::time::Instant> {
        None
    }
    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String> {
        if self.hidden {
            return Ok(SurfaceStep::default());
        }
        if let Some(result) = self.record.results.borrow().first() {
            assert!(
                result.try_result().is_none(),
                "opening cannot succeed before its first root commit"
            );
        }
        engine.set_scale(2.0);
        engine.frame(&mut OffscreenTarget::new(120, 60), None)?;
        self.record.mounted.set(self.record.mounted.get() + 1);
        self.closed = true;
        Ok(SurfaceStep { drew: true })
    }
    fn is_closed(&self) -> bool {
        self.closed
    }
    fn request_close(&mut self) {
        self.closed = true;
    }
    fn take_copies(&mut self, _: &mut Engine) -> Vec<ClipboardCopy> {
        Vec::new()
    }
}

struct Process(Rc<Record>);

impl Application for Process {
    fn window_closed(&mut self, window: WindowId, _: crate::app::CloseReason, cx: &mut AppCx<'_>) {
        self.0.closed.borrow_mut().push(window);
        assert!(cx.windows().is_empty());
        assert!(self.0.handle.borrow().as_ref().unwrap().info().is_err());
    }
}

struct RecordingSource {
    calls: Mutex<Vec<Option<Vec<String>>>>,
    revision: AtomicU64,
}

impl ui_core::TranslationSource for RecordingSource {
    fn text(&self, id: &str) -> String {
        id.to_string()
    }

    fn text_with(&self, id: &str, _: &[(&str, ui_core::TranslationArg<'_>)]) -> String {
        id.to_string()
    }

    fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    fn set_languages(&self, fixed: Option<&[String]>) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(fixed.map(|tags| tags.to_vec()));
        self.revision.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

#[test]
fn a_language_change_reaches_the_installed_source() {
    let record = Rc::new(Record::default());
    let source = Arc::new(RecordingSource {
        calls: Mutex::new(Vec::new()),
        revision: AtomicU64::new(0),
    });
    let mut props = ui_core::Props::new();
    props.set(Arc::clone(&source) as Arc<dyn ui_core::TranslationSource>);
    let mut options = AppOptions::daemon();
    options.style_env = Some(ui_core::Env::with_props(None, (), props));
    assert!(
        options
            .style_env
            .as_ref()
            .unwrap()
            .property::<Arc<dyn ui_core::TranslationSource>>()
            .is_some()
    );
    application::run(Box::new(TestBackend(Rc::clone(&record))), options, |cx| {
        cx.set_languages(LanguagePolicy::Fixed(vec!["zh-CN".into()]));
        cx.quit();
        Ok(Process(Rc::clone(&record)))
    })
    .expect("the process runs");
    assert_eq!(
        *source.calls.lock().unwrap(),
        vec![Some(vec!["zh-CN".to_string()])]
    );
    assert_eq!(source.revision(), 1);
}

#[test]
fn independent_windows_report_mount_failure_cancellation_and_teardown_without_legacy_views() {
    let record = Rc::new(Record::default());
    let state = Rc::clone(&record);
    application::run(
        Box::new(TestBackend(Rc::clone(&record))),
        AppOptions::daemon()
            .with_theme(ThemePolicy::Dark)
            .with_motion(MotionPolicy::Full)
            .with_languages(LanguagePolicy::Fixed(vec!["zh-CN".into()])),
        move |cx| {
            let process_value = cx.signal(11);
            let factory_state = Rc::clone(&state);
            let mut opening = cx.open_window(
                WindowOptions::window("test", "success", (999, 999)),
                move |window| {
                    assert_eq!(window.theme(), ThemePreference::Dark);
                    assert_eq!(window.motion(), MotionPreference::Full);
                    assert_eq!(
                        window.language(),
                        LanguagePreference::Fixed(vec!["zh-CN".into()])
                    );
                    assert_eq!(process_value.get(), 11);
                    factory_state
                        .initialized
                        .set(factory_state.initialized.get() + 1);
                    assert_eq!(window.info().size, ui_core::Size::new(60.0, 30.0));
                    assert_eq!(window.info().scale, 2.0);
                    *factory_state.handle.borrow_mut() = Some(window.handle());
                    let count = window.signal(7);
                    ui_core::div()
                        .fill()
                        .child(ui_core::view::View::reactive(move |_| {
                            assert_eq!(count.get(), 7);
                            ui_core::div().background(Color::WHITE)
                        }))
                },
            );
            let waker = Waker::from(Arc::clone(&state.wake));
            assert!(matches!(
                Pin::new(&mut opening).poll(&mut Context::from_waker(&waker)),
                Poll::Pending
            ));
            state.results.borrow_mut().push(opening);
            let failure = cx.open_window(
                WindowOptions::window("test", "failure", (10, 10)),
                |_| -> ui_core::Div { panic!("native failure must not run the root factory") },
            );
            state.results.borrow_mut().push(failure);
            let cancelled = cx.open_window(
                WindowOptions::window("test", "cancelled", (10, 10)),
                |_| -> ui_core::Div { panic!("cancelled creation must not run the root factory") },
            );
            cancelled.cancel();
            state.results.borrow_mut().push(cancelled);
            let hidden = cx.open_window(
                WindowOptions::window("test", "hidden", (10, 10)),
                |_| -> ui_core::Div {
                    panic!("unconfigured surface must not run the root factory")
                },
            );
            state.results.borrow_mut().push(hidden);
            let abandoned = cx
                .open_window(WindowOptions::window("test", "hidden", (10, 10)), |_| {
                    ui_core::div()
                });
            drop(abandoned);
            let late = cx.open_window(
                WindowOptions::window("test", "late-cancel", (10, 10)),
                |_| -> ui_core::Div {
                    panic!("cancelled native creation must not mount author content")
                },
            );
            state.results.borrow_mut().push(late);
            assert!(
                cx.windows().is_empty(),
                "reserved ids are not mounted windows"
            );
            Ok(Process(state))
        },
    )
    .unwrap();
    let results = record.results.borrow();
    assert!(results[0].try_result().unwrap().is_ok());
    assert!(
        matches!(results[1].try_result(), Some(Err(WindowOpenError::Platform(message))) if message.contains("injected"))
    );
    assert!(matches!(
        results[2].try_result(),
        Some(Err(WindowOpenError::Cancelled))
    ));
    assert!(matches!(
        results[3].try_result(),
        Some(Err(WindowOpenError::RuntimeClosed))
    ));
    assert!(matches!(
        results[4].try_result(),
        Some(Err(WindowOpenError::Cancelled))
    ));
    assert_eq!(record.initialized.get(), 1);
    assert_eq!(
        record.wake.0.load(Ordering::Relaxed),
        1,
        "mount completion wakes its observer once"
    );
    assert_eq!(record.mounted.get(), 1);
    assert_eq!(
        record.closed.borrow().len(),
        1,
        "failed and unopened windows are not closed-window notifications"
    );
    assert_eq!(
        &*record.opened.borrow(),
        &["success", "failure", "hidden", "hidden", "late-cancel"]
    );
    assert!(record.handle.borrow().as_ref().unwrap().info().is_err());
}

#[derive(Default)]
struct CloseRecord {
    requests: RefCell<Vec<crate::app::CloseReason>>,
    closed: RefCell<Vec<(WindowId, crate::app::CloseReason)>>,
}

struct CloseBackend(Rc<CloseRecord>);

impl Backend for CloseBackend {
    fn open(
        &mut self,
        spec: SurfaceSpec,
        _: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        Ok(Box::new(CloseSurface {
            turns: 0,
            platform_turns: usize::from(spec.name == "close") * 2,
            pending: None,
        }))
    }
    fn set_clipboard_copy(&mut self, _: ClipboardCopy) -> bool {
        false
    }
    fn serve_clipboard(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn flush(&mut self) {}
    fn wait(&mut self, _: Option<Duration>) -> Result<(), String> {
        Ok(())
    }
    fn should_quit(&self) -> bool {
        !self.0.closed.borrow().is_empty()
    }
}

struct CloseSurface {
    turns: usize,
    platform_turns: usize,
    pending: Option<crate::app::CloseReason>,
}

impl SurfaceHandle for CloseSurface {
    fn next_deadline(&self, _: &Engine) -> Option<std::time::Instant> {
        None
    }
    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String> {
        engine.frame(&mut OffscreenTarget::new(120, 60), None)?;
        if self.turns < self.platform_turns {
            self.pending = Some(crate::app::CloseReason::Platform);
        }
        self.turns += 1;
        Ok(SurfaceStep { drew: true })
    }
    fn is_closed(&self) -> bool {
        false
    }
    fn request_close(&mut self) {
        self.pending = Some(crate::app::CloseReason::Programmatic);
    }
    fn take_close_request(&mut self) -> Option<crate::app::CloseReason> {
        self.pending.take()
    }
    fn take_copies(&mut self, _: &mut Engine) -> Vec<ClipboardCopy> {
        Vec::new()
    }
}

struct CloseProcess(Rc<CloseRecord>);

impl Application for CloseProcess {
    fn window_closed(
        &mut self,
        window: WindowId,
        reason: crate::app::CloseReason,
        _cx: &mut AppCx<'_>,
    ) {
        self.0.closed.borrow_mut().push((window, reason));
    }
}

#[test]
fn a_close_hook_cancels_once_then_accepts_the_next_request() {
    let record = Rc::new(CloseRecord::default());
    let process_record = Rc::clone(&record);
    application::run(
        Box::new(CloseBackend(Rc::clone(&record))),
        AppOptions::daemon(),
        move |cx| {
            let window_record = Rc::clone(&process_record);
            cx.open_window(
                WindowOptions::window("test", "close", (10, 10)),
                move |window| {
                    window.on_close_requested(move |request, _window| {
                        let mut requests = window_record.requests.borrow_mut();
                        requests.push(request.reason());
                        if requests.len() == 1 {
                            CloseDecision::Cancel
                        } else {
                            CloseDecision::Accept
                        }
                    });
                    ui_core::div().fill()
                },
            );
            Ok(CloseProcess(process_record))
        },
    )
    .expect("the process runs");
    assert_eq!(
        &*record.requests.borrow(),
        &[
            crate::app::CloseReason::Platform,
            crate::app::CloseReason::Platform
        ]
    );
    let closed = record.closed.borrow();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].1, crate::app::CloseReason::Platform);
}
