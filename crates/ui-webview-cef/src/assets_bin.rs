#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ui-webview-cef-assets: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        [] => {
            print_help();
            Ok(())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            print_help();
            Ok(())
        }
        [command] if command == "help" => {
            print_help();
            Ok(())
        }
        [command] if command == "discover" => {
            let assets = ui_webview_cef::assets::RuntimeAssets::discover()
                .map_err(|error| error.to_string())?;
            println!("{}", assets.root().display());
            Ok(())
        }
        [command] if command == "validate" => {
            let assets = ui_webview_cef::assets::RuntimeAssets::discover()
                .map_err(|error| error.to_string())?;
            print_runtime(&assets);
            Ok(())
        }
        [command, root] if command == "validate" => {
            let assets = ui_webview_cef::assets::RuntimeAssets::validate(root)
                .map_err(|error| error.to_string())?;
            print_runtime(&assets);
            Ok(())
        }
        [command, source, output] if command == "bundle" => {
            let report = ui_webview_cef::assets::bundle(source, output)
                .map_err(|error| error.to_string())?;
            println!(
                "CEF bundle written to {} ({} files, {} bytes)",
                report.root.display(),
                report.files,
                report.bytes
            );
            Ok(())
        }
        _ => {
            print_help();
            Err("invalid arguments".into())
        }
    }
}

#[cfg(target_os = "linux")]
fn print_runtime(assets: &ui_webview_cef::assets::RuntimeAssets) {
    println!("CEF runtime valid: {}", assets.root().display());
    println!("library: {}", assets.library().display());
    println!("locales: {}", assets.locales().display());
}

#[cfg(target_os = "linux")]
fn print_help() {
    println!(
        "\
Usage:
  ui-webview-cef-assets discover
  ui-webview-cef-assets validate [CEF_ROOT]
  ui-webview-cef-assets bundle CEF_ROOT OUTPUT

CEF_ROOT may be a package root containing Release/ or a runtime directory.
OUTPUT must not exist. The bundle command copies the runtime and CEF notices.
Use a dedicated directory under $HOME/Projects for large packaging outputs."
    );
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("ui-webview-cef-assets currently supports Linux only");
    std::process::ExitCode::FAILURE
}
