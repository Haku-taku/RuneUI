use std::sync::Arc;
use std::time::{Duration, Instant};

use ui_core::Waker;
use ui_webview::{
    WebViewButton, WebViewFrame, WebViewInput, WebViewModifiers, WebViewOptions, WebViewViewport,
};
use ui_webview_wpe::{WpeOptions, WpeWebViews};

struct NoopWaker;

impl Waker for NoopWaker {
    fn wake(&self) {}
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = WpeWebViews::open(WpeOptions::discover()?, Arc::new(NoopWaker))?;
    let view = host.create(WebViewOptions {
        url: "data:text/html,<body style='margin:0;background:%23173a5e;color:white'><h1>WPE dma-buf</h1></body>".into(),
        viewport: WebViewViewport {
            x: 0.0,
            y: 0.0,
            width: 640,
            height: 360,
            scale: 1.5,
        },
        surface: None,
    })?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut observed = Vec::new();
    while Instant::now() < deadline {
        host.pump();
        for event in view.take_events() {
            println!("event: {event:?}");
            observed.push(event);
        }
        match view.take_frame() {
            Some(WebViewFrame::Texture(surface)) => {
                let image = surface
                    .image(1)
                    .ok_or("WPE texture did not expose an image")?;
                if (image.width, image.height) != (960, 540) {
                    return Err(format!(
                        "WPE ignored viewport scale: expected 960x540, got {}x{}",
                        image.width, image.height
                    )
                    .into());
                }
                let external = matches!(
                    image.source,
                    ui_core::render::draw::ImageSource::External(_)
                );
                if !external {
                    return Err("WPE texture did not use ImageSource::External".into());
                }
                view.input(WebViewInput::PointerMove {
                    x: 32.0,
                    y: 32.0,
                    leave: false,
                    modifiers: WebViewModifiers::default(),
                })?;
                for pressed in [true, false] {
                    view.input(WebViewInput::PointerButton {
                        x: 32.0,
                        y: 32.0,
                        button: WebViewButton::Left,
                        pressed,
                        clicks: 1,
                        modifiers: WebViewModifiers::default(),
                    })?;
                }
                println!(
                    "PASS texture {}x{} external={} pointer-down/up",
                    image.width, image.height, external
                );
                view.close();
                host.close_all();
                return Ok(());
            }
            Some(WebViewFrame::Pixels(pixels)) => {
                return Err(
                    format!("unexpected CPU frame {}x{}", pixels.width, pixels.height).into(),
                );
            }
            Some(WebViewFrame::Visual(_)) => return Err("unexpected visual frame".into()),
            Some(_) => return Err("unexpected future WPE frame carrier".into()),
            None => {}
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    host.close_all();
    Err(format!("timed out waiting for a WPE frame; events: {:?}", observed).into())
}
