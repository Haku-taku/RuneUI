//! A local page rendered inside the engine's window, with a deterministic input script.
//! Run only in the nested session; WEBVIEW_INTERACTIVE=1 leaves input to the user.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::task::{Context, Wake, Waker};
use std::time::{Duration, Instant};

use ui_core::{Color, Decl, Id, NodeKind, Point};
use ui_platform::host::Backend;
use ui_platform::{App, AppLoop, HostSession, SessionOptions, SurfaceSpec};
use ui_platform_wayland::{Session, WaylandBackend};
use ui_webview::*;

const IMAGE: u64 = 0x77656276696577;

struct Page;

#[derive(Default)]
struct Updates(AtomicUsize);

impl Wake for Updates {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

impl App for Page {
    fn view(&mut self, _: &mut ui_core::Cx<'_>) -> Box<dyn ui_platform::Element> {
        ui_platform::from_decl(
            Decl::container(Id::str("browser"), NodeKind::Column)
                .background(Color::BLACK, ui_core::Corners::ZERO)
                .background_image(IMAGE, ui_core::tree::ImageFit::Fill),
        )
    }
}

fn data_url(html: &str) -> String {
    format!(
        "data:text/html,{}",
        percent_encoding::utf8_percent_encode(html, percent_encoding::NON_ALPHANUMERIC)
    )
}

fn colour(frame: &WebViewPixels, x: u32, y: u32) -> Option<[u8; 4]> {
    let offset = (y as usize * frame.width as usize + x as usize).checked_mul(4)?;
    frame.rgba.get(offset..offset + 4)?.try_into().ok()
}

fn click(view: &dyn WebView, x: f32, y: f32) -> Result<(), WebViewError> {
    view.set_focus(true)?;
    for pressed in [true, false] {
        view.input(WebViewInput::PointerButton {
            x,
            y,
            button: WebViewButton::Left,
            pressed,
            clicks: 1,
            modifiers: WebViewModifiers::default(),
        })?;
    }
    Ok(())
}

fn input(
    view: &dyn WebView,
    event: &ui_core::Event,
    flags: &mut WebViewModifiers,
    pointer: &mut Point,
) -> Result<(), WebViewError> {
    let translated = match event {
        ui_core::Event::Modifiers(modifiers) => {
            flags.shift = modifiers.shift;
            flags.control = modifiers.ctrl;
            flags.alt = modifiers.alt;
            flags.meta = modifiers.logo;
            None
        }
        ui_core::Event::PointerMoved { pos } => {
            *pointer = *pos;
            Some(WebViewInput::PointerMove {
                x: pos.x,
                y: pos.y,
                leave: false,
                modifiers: *flags,
            })
        }
        ui_core::Event::PointerLeft => Some(WebViewInput::PointerMove {
            x: pointer.x,
            y: pointer.y,
            leave: true,
            modifiers: *flags,
        }),
        ui_core::Event::PointerPressed { pos, button }
        | ui_core::Event::PointerReleased { pos, button } => {
            let pressed = matches!(event, ui_core::Event::PointerPressed { .. });
            view.set_focus(true)?;
            let button = match button {
                ui_core::PointerButton::Primary => {
                    flags.left_button = pressed;
                    WebViewButton::Left
                }
                ui_core::PointerButton::Middle => {
                    flags.middle_button = pressed;
                    WebViewButton::Middle
                }
                ui_core::PointerButton::Secondary => {
                    flags.right_button = pressed;
                    WebViewButton::Right
                }
            };
            Some(WebViewInput::PointerButton {
                x: pos.x,
                y: pos.y,
                button,
                pressed,
                clicks: 1,
                modifiers: *flags,
            })
        }
        ui_core::Event::Text(text) => Some(WebViewInput::Text(text.clone())),
        ui_core::Event::KeyPressed { key }
        | ui_core::Event::KeyRepeated { key }
        | ui_core::Event::KeyReleased { key } => Some(WebViewInput::Key {
            key: *key,
            pressed: !matches!(event, ui_core::Event::KeyReleased { .. }),
            modifiers: *flags,
        }),
        ui_core::Event::Scroll {
            pos,
            delta,
            input: scroll,
        } => Some(WebViewInput::Scroll {
            x: pos.x,
            y: pos.y,
            delta_x: delta.x,
            delta_y: delta.y,
            scroll: *scroll,
            modifiers: *flags,
        }),
        ui_core::Event::Focused(focused) => {
            view.set_focus(*focused)?;
            None
        }
        _ => None,
    };
    if let Some(input) = translated {
        view.input(input)?;
    }
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut backend = WaylandBackend::connect()?;
    let webviews = backend
        .webviews()
        .ok_or("WebView capability unavailable; check the framework-reported runtime diagnostic")?;
    let view = webviews.create(WebViewOptions {
        url: data_url(include_str!("webview.html")),
        viewport: WebViewViewport {
            x: 0.0,
            y: 0.0,
            width: 640,
            height: 360,
            scale: 1.0,
        },
        surface: None,
    })?;
    let reader = if webviews.capabilities().carrier == WebViewCarrier::Texture {
        Some(ui_gpu_egl::external::DmaBufCopier::open()?)
    } else {
        None
    };
    let mut session = Session::open_on(
        backend.link(),
        AppLoop::new(Page),
        SessionOptions {
            surface: SurfaceSpec::window("ui-webview", "WebView", (640, 360)),
            uncapped: false,
            cpu_presenter: false,
        },
    )?;
    let interactive = std::env::var_os("WEBVIEW_INTERACTIVE").is_some();
    let until = Instant::now() + Duration::from_secs(if interactive { 300 } else { 30 });
    let mut stage = 0;
    let updates = Arc::new(Updates::default());
    let waker = Waker::from(Arc::clone(&updates));
    let mut context = Context::from_waker(&waker);
    let mut flags = WebViewModifiers::default();
    let mut pointer = Point::new(0.0, 0.0);
    let mut viewport = WebViewViewport {
        x: 0.0,
        y: 0.0,
        width: 640,
        height: 360,
        scale: 1.0,
    };
    while !session.finished() && Instant::now() < until {
        webviews.pump();
        for event in view.take_events() {
            match event {
                WebViewEvent::LoadFailed { url, reason } => {
                    return Err(format!("load failed: {url}: {reason}").into());
                }
                WebViewEvent::ProcessFailed(_) if stage == 6 => {
                    println!("PASS renderer failure event");
                    view.close();
                    stage = 5;
                }
                WebViewEvent::ProcessFailed(reason) => return Err(reason.into()),
                _ => {}
            }
        }
        if let Some(frame) = view.take_frame() {
            let (frame, image) = match frame {
                WebViewFrame::Pixels(frame) => {
                    let image = frame.image(IMAGE);
                    (frame, image)
                }
                WebViewFrame::Texture(surface) => {
                    let entry = surface.image(IMAGE).ok_or("GPU surface has no image")?;
                    let ui_core::render::draw::ImageSource::External(image) = &entry.source else {
                        return Err("GPU image is not external".into());
                    };
                    let image = image
                        .as_any()
                        .downcast_ref::<ui_gpu_egl::external::DmaBufImage>()
                        .ok_or("GPU image is not dma-buf")?;
                    let rgba = reader
                        .as_ref()
                        .ok_or("GPU probe unavailable")?
                        .read_pixels(image)?;
                    (
                        WebViewPixels {
                            width: image.width,
                            height: image.height,
                            rgba: Arc::new(rgba),
                        },
                        entry,
                    )
                }
                _ => return Err("unsupported browser carrier".into()),
            };
            if !interactive {
                match stage {
                    0 if colour(&frame, 30, 30) == Some([32, 64, 192, 255]) => {
                        println!("PASS local page pixels");
                        click(&*view, 30.0, 30.0)?;
                        stage = 1;
                    }
                    1 if colour(&frame, 30, 30) == Some([32, 192, 64, 255]) => {
                        println!("PASS pointer click");
                        click(&*view, 30.0, 90.0)?;
                        view.input(WebViewInput::Text("ui".into()))?;
                        stage = 2;
                    }
                    2 if colour(&frame, 30, 160) == Some([192, 64, 32, 255]) => {
                        println!("PASS focus and committed text");
                        for pressed in [true, false] {
                            view.input(WebViewInput::Key {
                                key: ui_core::Key::Backspace,
                                pressed,
                                modifiers: WebViewModifiers::default(),
                            })?;
                        }
                        stage = 7;
                    }
                    7 if colour(&frame, 30, 160) == Some([64, 192, 192, 255]) => {
                        println!("PASS named keyboard key");
                        view.input(WebViewInput::Scroll {
                            x: 400.0,
                            y: 200.0,
                            delta_x: 0.0,
                            delta_y: 400.0,
                            scroll: ui_core::input::scroll::ScrollInput {
                                source: ui_core::input::scroll::ScrollSource::Wheel,
                                precision: ui_core::input::scroll::ScrollPrecision::Discrete,
                                ..Default::default()
                            },
                            modifiers: WebViewModifiers::default(),
                        })?;
                        stage = 8;
                    }
                    8 if colour(&frame, 30, 60) == Some([160, 176, 192, 255]) => {
                        println!("PASS scroll direction");
                        view.resize(WebViewViewport {
                            x: 0.0,
                            y: 0.0,
                            width: 720,
                            height: 420,
                            scale: 1.5,
                        })?;
                        stage = 3;
                    }
                    3 if (frame.width, frame.height) == (1080, 630) => {
                        println!("PASS resize and raster scale");
                        view.navigate(&data_url("<style>html{background:#c020c0}</style>"))?;
                        stage = 4;
                    }
                    4 if colour(&frame, 30, 30) == Some([192, 32, 192, 255]) => {
                        println!("PASS navigation");
                        if std::env::var_os("WEBVIEW_FAILURE_TEST").is_some() {
                            view.navigate("chrome://kill")?;
                            stage = 6;
                        } else {
                            view.navigate("about:blank")?;
                            view.close();
                            stage = 5;
                        }
                    }
                    _ => {}
                }
            }
            session.lp_mut().register_image(image);
            session.lp_mut().invalidate_build();
        }
        session.step()?;
        if stage != 5 {
            for event in session.events() {
                input(&*view, event, &mut flags, &mut pointer)?;
            }
        }
        if interactive {
            let (width, height) = session.logical_size();
            let size = WebViewViewport {
                x: 0.0,
                y: 0.0,
                width,
                height,
                scale: session.scale(),
            };
            if size != viewport {
                view.resize(size)?;
                viewport = size;
            }
        }
        if stage == 5 {
            ui_platform::Host::new(Box::new(backend)).run_until(None)?;
            if !webviews.is_idle() {
                return Err("host returned with live browser callbacks".into());
            }
            if updates.0.load(Ordering::Relaxed) == 0 {
                return Err("browser update never woke its waiter".into());
            }
            println!("PASS update wake");
            println!("PASS asynchronous close");
            return Ok(());
        }
        let _readiness = view.poll_update(&mut context);
        let wait = webviews
            .next_deadline()
            .map(|at| at.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(30))
            .min(Duration::from_millis(10));
        backend.wait(Some(wait))?;
    }
    view.close();
    if interactive {
        Ok(())
    } else {
        Err(format!("webview acceptance stopped at stage {stage}").into())
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("webview: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
