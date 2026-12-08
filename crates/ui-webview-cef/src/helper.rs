#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match ui_webview_cef::execute_subprocess() {
        Ok(code) => std::process::ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            eprintln!("webview helper: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the CEF helper currently supports Linux only");
    std::process::ExitCode::FAILURE
}
