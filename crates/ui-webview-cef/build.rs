use std::path::{Path, PathBuf};

#[path = "src/runtime_manifest.rs"]
mod runtime_manifest;

fn main() {
    println!("cargo:rerun-if-env-changed=UI_WEBVIEW_CEF_ROOT");
    println!("cargo:rerun-if-env-changed=UI_WEBVIEW_CEF_RESOURCES");
    if std::env::var_os("CARGO_FEATURE_RUNTIME").is_none() {
        return;
    }
    // Validate a configured package without embedding or copying its large runtime files.
    let root = std::env::var_os("UI_WEBVIEW_CEF_ROOT")
        .or_else(|| std::env::var_os("UI_WEBVIEW_CEF_RESOURCES"))
        .map(PathBuf::from);
    let Some(root) = root else {
        return;
    };
    let Some(runtime) = runtime_directory(&root) else {
        panic!(
            "UI_WEBVIEW_CEF_ROOT/UI_WEBVIEW_CEF_RESOURCES does not contain a complete \
             CEF runtime (library, resource packs, ICU, V8 snapshot and en-US locale): {}",
            root.display()
        );
    };
    let runtime = match std::fs::canonicalize(&runtime) {
        Ok(runtime) => runtime,
        Err(error) => panic!(
            "could not resolve CEF runtime path {}: {error}",
            runtime.display()
        ),
    };
    println!(
        "cargo:rustc-env=UI_WEBVIEW_CEF_BUILD_ROOT={}",
        runtime.display()
    );
}

fn runtime_directory(root: &Path) -> Option<PathBuf> {
    [root.to_path_buf(), root.join("Release")]
        .into_iter()
        .find(|candidate| {
            runtime_manifest::REQUIRED_FILES
                .iter()
                .all(|file| candidate.join(file).is_file())
                && candidate.join(runtime_manifest::REQUIRED_LOCALE).is_file()
        })
}
