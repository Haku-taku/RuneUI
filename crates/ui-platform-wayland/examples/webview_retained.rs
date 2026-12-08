//! Retained browser placement and focus acceptance. Run inside the nested session.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::render::transform::{TransformList, TransformOperation};
use ui_core::{
    Div, Event, Focusability, Interactive, Key, Modifiers, ParentElement, Point, PointerButton,
    Styled, View,
};
use ui_platform::app::{AppOptions, Script, WindowOptions};
use ui_platform::application::{self, Application};
use ui_platform::host::Backend;
use ui_platform_wayland::WaylandBackend;
use ui_webview::*;

struct Process;
impl Application for Process {}

struct Observed {
    view: Rc<dyn WebView>,
    pending: RefCell<Option<WebViewFrame>>,
    latest: RefCell<Option<WebViewPixels>>,
    closes: Cell<usize>,
    closed_event: Cell<bool>,
    reader: Option<ui_gpu_egl::external::DmaBufCopier>,
    gpu_frames: Cell<usize>,
}

impl Observed {
    fn observe(
        &self,
        frame: &WebViewFrame,
    ) -> Result<Option<WebViewPixels>, Box<dyn std::error::Error>> {
        match frame {
            WebViewFrame::Pixels(pixels) => Ok(Some(pixels.clone())),
            WebViewFrame::Texture(surface) => {
                let entry = surface.image(1).ok_or("texture has no image")?;
                let ui_core::render::draw::ImageSource::External(image) = &entry.source else {
                    return Err("texture image is not external".into());
                };
                let image = image
                    .as_any()
                    .downcast_ref::<ui_gpu_egl::external::DmaBufImage>()
                    .ok_or("texture is not dma-buf")?;
                let rgba = self
                    .reader
                    .as_ref()
                    .ok_or("no GPU readback probe")?
                    .read_pixels(image)?;
                self.gpu_frames.set(self.gpu_frames.get() + 1);
                Ok(Some(WebViewPixels {
                    width: image.width,
                    height: image.height,
                    rgba: Arc::new(rgba),
                }))
            }
            _ => Err("unexpected frame carrier".into()),
        }
    }
}

impl WebView for Observed {
    fn id(&self) -> WebViewId {
        self.view.id()
    }
    fn capabilities(&self) -> WebViewCapabilities {
        self.view.capabilities()
    }
    fn navigate(&self, url: &str) -> Result<(), WebViewError> {
        self.view.navigate(url)
    }
    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
        self.view.resize(viewport)
    }
    fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
        self.view.set_visible(visible)
    }
    fn set_focus(&self, focused: bool) -> Result<(), WebViewError> {
        self.view.set_focus(focused)
    }
    fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
        self.view.input(input)
    }
    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        self.view.respond(response)
    }
    fn poll_update(&self, context: &mut Context<'_>) -> Poll<Result<(), WebViewError>> {
        if self.pending.borrow().is_some() {
            Poll::Ready(Ok(()))
        } else {
            self.view.poll_update(context)
        }
    }
    fn take_frame(&self) -> Option<WebViewFrame> {
        let frame = self.pending.take().or_else(|| self.view.take_frame());
        if let Some(frame) = &frame {
            match self.observe(frame) {
                Ok(pixels) => *self.latest.borrow_mut() = pixels,
                Err(error) => eprintln!("GPU probe: {error}"),
            }
        }
        frame
    }
    fn take_events(&self) -> Vec<WebViewEvent> {
        let events = self.view.take_events();
        if events
            .iter()
            .any(|event| matches!(event, WebViewEvent::Closed))
        {
            self.closed_event.set(true);
        }
        events
    }
    fn close(&self) {
        self.closes.set(self.closes.get() + 1);
        self.view.close();
    }
}

fn colour(frame: &WebViewPixels, x: u32, y: u32) -> Option<[u8; 4]> {
    let x = x.checked_mul(frame.width)? / 480;
    let y = y.checked_mul(frame.height)? / 280;
    let offset = (y as usize * frame.width as usize + x as usize).checked_mul(4)?;
    frame.rgba.get(offset..offset + 4)?.try_into().ok()
}

fn click(events: &mut Vec<Event>, x: f32, y: f32) {
    let pos = Point::new(x, y);
    events.extend([
        Event::PointerMoved { pos },
        Event::PointerPressed {
            pos,
            button: PointerButton::Primary,
        },
        Event::PointerReleased {
            pos,
            button: PointerButton::Primary,
        },
    ]);
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut backend = WaylandBackend::connect()?;
    let service = backend.webviews().ok_or("WebView unavailable")?;
    let accelerated = service.capabilities().carrier == WebViewCarrier::Texture;
    let browser = Rc::new(Observed {
        view: service.create(WebViewOptions {
            url: format!(
                "data:text/html,{}",
                percent_encoding::utf8_percent_encode(
                    include_str!("webview.html"),
                    percent_encoding::NON_ALPHANUMERIC
                )
            ),
            viewport: WebViewViewport {
                x: 0.0,
                y: 0.0,
                width: 480,
                height: 280,
                scale: 1.0,
            },
            surface: None,
        })?,
        pending: RefCell::new(None),
        latest: RefCell::new(None),
        closes: Cell::new(0),
        closed_event: Cell::new(false),
        reader: if accelerated {
            Some(ui_gpu_egl::external::DmaBufCopier::open()?)
        } else {
            None
        },
        gpu_frames: Cell::new(0),
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        service.pump();
        if let Some(frame) = browser.view.take_frame() {
            let loaded = browser
                .observe(&frame)?
                .is_some_and(|pixels| colour(&pixels, 30, 30) == Some([32, 64, 192, 255]));
            *browser.pending.borrow_mut() = Some(frame);
            if loaded {
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err("local page did not load".into());
        }
        backend.wait(Some(Duration::from_millis(10)))?;
    }
    let control = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    let mut events = vec![Event::Focused(true)];
    // Padding and translation place the browser at (50, 40), away from the window origin.
    click(&mut events, 80.0, 70.0);
    events.extend([
        Event::Modifiers(control),
        Event::KeyPressed {
            key: Key::Char('k'),
        },
        Event::KeyReleased {
            key: Key::Char('k'),
        },
        Event::Modifiers(Modifiers::NONE),
    ]);
    click(&mut events, 80.0, 130.0);
    events.extend([
        Event::Text("ui".into()),
        Event::KeyPressed {
            key: Key::Backspace,
        },
        Event::KeyReleased {
            key: Key::Backspace,
        },
    ]);
    click(&mut events, 580.0, 60.0);
    events.push(Event::Text("must stay outside browser".into()));
    let interactive = std::env::var_os("WEBVIEW_INTERACTIVE").is_some();
    let options = AppOptions::default().with_script(Script {
        events: if interactive { Vec::new() } else { events },
        duration: Some(Duration::from_secs(if interactive { 300 } else { 10 })),
        close_after: (!interactive).then_some(Duration::from_secs(3)),
        dump: std::env::var_os("WEBVIEW_DUMP").map(Into::into),
        ..Script::default()
    });
    let shortcuts = Rc::new(Cell::new(0));
    let failures = Rc::new(RefCell::new(Vec::new()));
    application::run(Box::new(backend), options, {
        let browser = browser.clone();
        let shortcuts = shortcuts.clone();
        let failures = failures.clone();
        move |app| {
            app.open_window(
                WindowOptions::window("ui-webview-retained", "WebView", (680, 380)),
                move |_| {
                    let browser = WebViewElement::new(browser)
                        .width(480.0)
                        .height(280.0)
                        .transform(TransformList::new([TransformOperation::Translate {
                            x: ui_core::Len::Px(10.0),
                            y: ui_core::Len::Px(0.0),
                        }]))
                        .on_event(move |event| {
                            if let WebViewEvent::ProcessFailed(reason)
                            | WebViewEvent::LoadFailed { reason, .. } = event
                            {
                                failures.borrow_mut().push(reason);
                            }
                        });
                    View::from(
                        Div::new()
                            .row()
                            .fill()
                            .padding(40.0)
                            .gap(30.0)
                            .window_shortcut(
                                KeyChord::new(Key::Char('k'), control),
                                ShortcutId("host"),
                            )
                            .on(ui_core::EventKind::Shortcut, move |_| {
                                shortcuts.set(shortcuts.get() + 1)
                            })
                            .child(browser)
                            .child(
                                Div::new()
                                    .width(80.0)
                                    .height(80.0)
                                    .focusability(Focusability::Sequential),
                            ),
                    )
                },
            );
            Ok(Process)
        }
    })?;
    if !interactive {
        if accelerated {
            if browser.gpu_frames.get() == 0 {
                return Err("WebView never delivered a GPU frame".into());
            }
            println!("PASS accelerated dma-buf callback and GPU copy");
        }
        if !failures.borrow().is_empty() {
            return Err(format!("browser failed: {:?}", failures.borrow()).into());
        }
        let pixels = browser.latest.borrow();
        let pixels = pixels
            .as_ref()
            .ok_or("retained browser never published pixels")?;
        if colour(pixels, 30, 30) != Some([32, 192, 64, 255]) {
            return Err("transformed node click missed the page".into());
        }
        if colour(pixels, 30, 160) != Some([64, 192, 192, 255]) {
            return Err("committed text, Backspace or native focus handoff failed".into());
        }
        if shortcuts.get() != 1 {
            return Err("window shortcut did not run exactly once".into());
        }
        if (browser.closes.get() == 0 && !browser.closed_event.get()) || !service.is_idle() {
            return Err("host teardown left live browser callbacks".into());
        }
        println!("PASS retained node pixels and transformed pointer");
        println!("PASS committed text, named key and native sibling focus");
        println!("PASS window shortcut before browser input");
        println!("PASS retained window shutdown and asynchronous close");
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("webview retained: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
