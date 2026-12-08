# ui-webview-cef

This crate owns the optional Linux CEF provider, its runtime discovery, and the
packaging layout for CEF binary assets. Applications use
`ui_host::webview::WebViewHostExt::webviews()` and never locate the browser
helper or arrange CEF's resource files themselves. The provider implements the
backend-neutral `ui-webview` contract and does not depend on `ui-platform`.

The `runtime` feature compiles the provider. It dynamically loads
`libcef.so`, so an application still starts and reports WebView as unavailable
when the runtime is absent. The vendored `cef-dll-sys` uses the matching
158.0.7 CEF API and does not download a binary during a normal Cargo build.

## Development runtime

Set `UI_WEBVIEW_CEF_ROOT` when compiling with `runtime` if the framework should
record a non-default CEF package directory:

```sh
cd ui
UI_WEBVIEW_CEF_ROOT=/absolute/path/to/cef_binary \
  cargo check --release -p ui-webview-cef --features runtime
```

The path may name either the extracted CEF package root or its `Release`
directory. At run time, discovery checks `UI_WEBVIEW_CEF_RESOURCES`,
`UI_WEBVIEW_CEF_ROOT`, the recorded development root, executable-adjacent `cef/`
and `cef-runtime/` directories, and
`$XDG_DATA_HOME/ui/webview-cef`.

## Packaging

The framework binary validates and creates deployment bundles:

```sh
cd ui
cargo run --release -p ui-webview-cef --bin ui-webview-cef-assets -- \
  validate /absolute/path/to/cef_binary
cargo run --release -p ui-webview-cef --bin ui-webview-cef-assets -- \
  bundle /absolute/path/to/cef_binary \
  "$HOME/Projects/ui-package/cef"
```

`bundle` copies the complete validated runtime into a new directory and adds
CEF's `LICENSE.txt`, `CREDITS.html`, optional `README.txt`, and a generated
`bundle.json` file listing the packaged files and sizes. It refuses an existing
output directory. Packaging outputs are large; use a dedicated directory under
`$HOME/Projects` rather than a memory-backed temporary directory. Deploy the
completed directory as `cef/` or `cef-runtime/` beside the application
executable, or place it in the framework-managed XDG data directory.
