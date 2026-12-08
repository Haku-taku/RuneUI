//! The process's local channel and global hotkeys, exercised through `Host` on Win32.
//!
//! Run: `cargo run -p ui-platform-win32 --example host_services --release`
//!
//! A client thread connects to the named pipe, sends one message and reads the answer, then
//! posts the `WM_HOTKEY` the system would post for the bound chord; both must reach the
//! handlers the probe registered before the run ends.

#[cfg(windows)]
fn main() {
    if let Err(error) = windows_main() {
        eprintln!("host_services: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the Win32 backend is Windows only");
}

#[cfg(windows)]
fn windows_main() -> Result<(), String> {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use ui_core::input::event::{Key, Modifiers};
    use ui_core::input::shortcut::{KeyChord, ShortcutId};
    use ui_core::{Id, NodeKind};
    use ui_platform::Container;
    use ui_platform::app::{App, AppCtx, AppOptions, Root, WindowCtx};
    use ui_platform_win32::Win32Backend;

    const PIPE: &str = "ui-host-services-probe";
    const HOTKEY: ShortcutId = ShortcutId("probe.hotkey");

    /// A process with no window: it exists for its channel and its global hotkey. The
    /// client on another thread proves both doors, so the loop only has to stay up.
    struct Probe {
        events: Arc<Mutex<Vec<String>>>,
        started: Instant,
    }

    impl Probe {
        fn record(&self, text: String) {
            self.events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(text);
        }
    }

    impl App for Probe {
        fn view(&mut self, _window: &mut WindowCtx, _cx: &mut ui_core::cx::Cx<'_>) -> Root {
            // A daemon opens no surface, so this root is never drawn; it exists because
            // every app must be able to draw one.
            Root::Element(Box::new(Container::new(
                Id::str("daemon"),
                NodeKind::Column,
            )))
        }

        fn message(
            &mut self,
            bytes: &[u8],
            reply: &mut dyn ui_platform::ipc::Reply,
            _ctx: &mut AppCtx,
        ) {
            let message = String::from_utf8_lossy(bytes).into_owned();
            self.record(format!("message:{message}"));
            let answer = format!("pong:{message}");
            if let Err(error) = reply.send(answer.as_bytes()) {
                self.record(format!("reply-failed:{error}"));
            }
        }

        fn hotkey(&mut self, id: ShortcutId, _ctx: &mut AppCtx) -> bool {
            self.record(format!("hotkey:{}", id.0));
            true
        }

        fn on_turn(&mut self, ctx: &mut AppCtx) {
            let events = self
                .events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let answered = events.iter().any(|event| event == "reply:pong:ping");
            let pressed = events.iter().any(|event| event == "hotkey:probe.hotkey");
            drop(events);
            if (answered && pressed) || self.started.elapsed() > Duration::from_secs(2) {
                ctx.quit();
            }
        }

        fn quit(&mut self, _ctx: &mut AppCtx) {
            let events = self
                .events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for event in events.iter() {
                println!("{event}");
            }
        }
    }

    let chord = KeyChord::new(
        Key::Char('p'),
        Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        },
    );
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let client_events = Arc::clone(&events);
    let client = std::thread::spawn(move || {
        let record = |text: String| {
            client_events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(text);
        };
        // Give the loop one turn first, so the pipe's first instance is listening.
        std::thread::sleep(Duration::from_millis(200));
        match exchange(PIPE, b"ping") {
            Ok(answer) => record(format!("reply:{answer}")),
            Err(error) => record(format!("client-failed:{error}")),
        }
        // What the system posts for the chord this probe bound: the first chord a fresh
        // registry takes is registration id 1, and the sink window is found by its class.
        match post_hotkey() {
            Ok(()) => {}
            Err(error) => record(format!("post-failed:{error}")),
        }
    });

    // A bind the platform refuses fails the run, which replaces the old "bound" report:
    // reaching the loop at all means the chord was taken.
    let options = AppOptions::daemon()
        .with_channel(PIPE)
        .with_hotkey(chord, HOTKEY);
    let result = ui_platform::runner::run(Box::new(Win32Backend::new()), options, |ctx| {
        let started = Instant::now();
        // A daemon has no window to turn the loop, so the end-of-run safety net is one
        // explicit wake: without it a client that never connects would block forever.
        ctx.set_deadline(Some(started + Duration::from_secs(2)));
        Ok(Probe {
            events: Arc::clone(&events),
            started,
        })
    });
    client.join().map_err(|_| "the client thread panicked")?;
    result?;

    let events = events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let answered = events.iter().any(|event| event == "reply:pong:ping");
    let pressed = events.iter().any(|event| event == "hotkey:probe.hotkey");
    if !answered {
        return Err(String::from("the channel never answered the client"));
    }
    if !pressed {
        return Err(String::from("the posted hotkey never reached the handler"));
    }
    println!("PASS: the channel answered and the hotkey reached its handler");
    Ok(())
}

/// Connect to `name`, send one message and read one answer.
#[cfg(windows)]
fn exchange(name: &str, message: &[u8]) -> Result<String, String> {
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, WriteFile,
    };
    use windows::Win32::System::Pipes::{PIPE_READMODE_MESSAGE, SetNamedPipeHandleState};
    use windows::core::PCWSTR;

    let path = format!(r"\\.\pipe\{name}");
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a terminated path that outlives the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR::from_raw(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|error| format!("connect: {error}"))?;
    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: the handle is open and `mode` outlives the call.
    if unsafe { SetNamedPipeHandleState(handle, Some(&mode), None, None) }.is_err() {
        let _ = unsafe { CloseHandle(handle) };
        return Err(String::from("the pipe refused message mode"));
    }
    let mut written = 0u32;
    // SAFETY: the handle is open and the slices outlive each call.
    unsafe { WriteFile(handle, Some(message), Some(&mut written), None) }
        .map_err(|error| format!("write: {error}"))?;
    let mut buffer = [0u8; 256];
    let mut read = 0u32;
    let result = unsafe { ReadFile(handle, Some(&mut buffer), Some(&mut read), None) }
        .map_err(|error| format!("read: {error}"));
    let _ = unsafe { CloseHandle(handle) };
    result?;
    let length = (read as usize).min(buffer.len());
    buffer
        .get(..length)
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .ok_or_else(|| String::from("read: short buffer"))
}

/// Post the message the system posts for a registered chord.
#[cfg(windows)]
fn post_hotkey() -> Result<(), String> {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, HWND_MESSAGE, PostMessageW, WM_HOTKEY,
    };
    use windows::core::PCWSTR;

    let class: Vec<u16> = ui_platform_win32::HOTKEY_WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the class name outlives the call; message-only windows are only found under
    // `HWND_MESSAGE`.
    let window: HWND = unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            PCWSTR::from_raw(class.as_ptr()),
            PCWSTR::null(),
        )
    }
    .map_err(|error| format!("find the hotkey window: {error}"))?;
    unsafe { PostMessageW(Some(window), WM_HOTKEY, WPARAM(1), LPARAM(0)) }
        .map_err(|error| format!("post WM_HOTKEY: {error}"))
}
