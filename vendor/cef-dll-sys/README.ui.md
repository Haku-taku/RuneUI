# Vendored cef-dll-sys

This directory contains **cef-dll-sys 158.1.0+158.0.7**, from the published
[crates.io archive](https://crates.io/api/v1/crates/cef-dll-sys/158.1.0%2B158.0.7/download).
`Cargo.toml` in the UI workspace selects it through `[patch.crates-io]`.
The application workspace repeats the patch because Cargo applies patches only
from the root workspace. Other consumers enabling `webview-cef` must select this
same path in their own workspace root.
The original package version, authors, repository, normalized manifest and
`Cargo.toml.orig` are retained. This is a local patch, not an upstream release.

## Provenance and patch maintenance

`provenance.json` records the archive SHA-256, upstream commit and path, original
file hashes, supplemental license/header sources, and patch hashes.
`patches/series` lists patches in application order; each unified diff has
[DEP-3](https://dep-team.pages.debian.net/deps/dep3/) metadata. The patches are
already applied. They include every change/addition to the upstream package,
including the restored licenses and the matching CEF headers used to verify ABI.
Maintenance metadata (`README.ui.md`, `provenance.json`, `verify.py`, and
`patches/`) is outside that patch payload.

The archive records upstream commit
`da1a10e485f12e3dd8af978bdfdfe1af0f850057`, repository
<https://github.com/tauri-apps/cef-rs>, path `sys/`. Use the published crate as the
patch baseline, because its manifest is normalized by Cargo. Do not regenerate
or reformat the checked-in platform bindings when updating this patch.

From `ui/`, verify offline with an original downloaded `.crate` file:

```sh
python3 vendor/cef-dll-sys/verify.py /absolute/path/cef-dll-sys-158.1.0+158.0.7.crate --work-dir "$HOME/Projects/ui-vendor-verification"
```

The verifier checks the archive and original files, replays the patches in a new
directory under `--work-dir`, and compares every payload file to this directory.
It also rejects unrecorded additions. No temporary build files go in `/tmp`.
When updating, refresh the diff and its provenance hashes together, then run this
verification and the loader integration test in `ui-webview-cef`.

## Local behavior

The optional `runtime-loading` feature affects Linux only. It parses the existing
target binding file with `syn`, preserving C types/layouts and callback fields,
and generates C ABI dispatch wrappers and a symbol table in Cargo's `OUT_DIR`.
The runtime feature skips the CEF binary download, C++ wrapper build and libcef
link directives. Other platforms and builds without it keep upstream behavior.

Call unsafe `runtime_loading::load_library` with a trusted absolute library path
before any CEF call, including string allocation. The loader checks the exact
CEF version, all generated symbols, and the experimental Linux API hash matching
the shipped bindings (`CEF_API_VERSION=999999`, from the retained CEF header).
It publishes a complete table atomically and pins the successful library until
process exit. Failed candidates may be retried; a different library cannot
replace a successful load. Wrappers invoked before loading panic as an API
misuse; missing or incompatible runtime files return `LoadError` at load time.

`ui-webview-cef` loads both in the host and in its helper. The host supplies the
canonical library path through `--ui-webview-cef-library`, including when an
application constructs `CefOptions` directly. Runtime files must come from a
trusted distribution; hash/version checks validate ABI, not code authenticity.

## Licenses and redistribution

The Rust crate is **Apache-2.0 OR MIT**. `LICENSE-APACHE` and `LICENSE-MIT` are
byte-for-byte copies from the upstream repository at the recorded commit. They
were missing from the published crate. The MIT copyright remains
`Copyright (c) 2023 Wu Yuwei`. The upstream crate and repository root contain no
`NOTICE` file. Local Rust changes use the same dual license and modified upstream
files carry a modification notice.

`upstream/cef_api_versions.h` and `upstream/cef_version.h` come from the matching
CEF 158.0.7 distribution and retain their BSD copyright/license headers.
`upstream/CEF-LICENSE.txt` retains CEF's distribution license. Their hashes and
exact source URLs are recorded separately from the Rust crate. These reference
headers are not compiled or used to download a runtime.

No libcef binary is vendored here. When shipping CEF/Chromium binaries, include
the runtime distribution's CEF license and Chromium/third-party notices as well
as these crate licenses. This source directory's dual license does not replace
the licenses and notices shipped with the browser runtime.
