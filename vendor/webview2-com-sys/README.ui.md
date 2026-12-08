# Vendored webview2-com-sys

This directory contains **webview2-com-sys 0.39.1** from the published crates.io
archive. The UI workspace selects it through `[patch.crates-io]`.

Upstream repository: <https://github.com/wravery/webview2-rs>  
Upstream commit: `edc2caf886175ccaebe86078c9cfe1ae2a187328`  
Path in repository: `crates/bindings`  
Archive SHA-256: `b3a07132775117d6065853d9d1178157b8c90e228de47129d6bce2c7edebedfb`

The original normalized manifest (`Cargo.toml`), crate manifest
(`Cargo.toml.orig`) and VCS metadata are retained. `patches/0001-dynamic-loader.patch`
records every local source change to those retained files. The patch makes the
generated bindings declarations available without embedding a link directive,
and disables the crate build script and its prebuilt loader payload. The runtime
loader resolves the entry points from `WebView2Loader.dll` in
`ui-platform-win32`.

The published archive omitted its license file, so `LICENSE` was restored from
the upstream repository at the recorded commit. The crate is MIT licensed and
the retained file identifies `Copyright (c) 2021 Bill Avery`.

The archive's `build.rs`, `x64/`, `x86/` and `arm64/` loader files are not copied.
They are no longer build inputs after `build = false`, and the application
supplies the x86-64 `WebView2Loader.dll` required by its deployment. This keeps
unused binary payloads and static-loader import libraries out of the repository.
No WebView2 Runtime, browser binaries or Microsoft notices are vendored here;
deployment of those files remains subject to their upstream licenses.

