# UI framework

The UI framework, as an independent workspace: the application depends on it,
never the other way round. Build and test from this directory.

## Crates

| crate | role |
|---|---|
| `ui-core` | retained tree, single-pass layout, draw list, damage, hit testing, frame clock |
| `ui-style` | style objects, common plane, materials, motion tables |
| `ui-design` | design-system data: MD3, Fluent, WinUI, Apple token tables |
| `ui-text` | font stack, fallback chain, line breaking, bidi, subpixel phases |
| `ui-text-fontique` | platform font provider, shaping, glyph rasterizer, atlas |
| `ui-paint` | `Primitives` → premultiplied pixels (CPU rasterizer, the reference) |
| `ui-paint-gpu` | GPU backend: EGL + GLES, SDF shapes, glyph atlas, effects, dma-buf targets |
| `ui-gpu-egl` | EGL context and dma-buf plumbing |
| `ui-platform` | app loop, view adapter, presentation targets, keyboard and pointer routing |
| `ui-platform-wayland` | XDG window, `wl_shm` and dma-buf buffers, fractional scale, IME |
| `ui-webview-wpe` | default Linux WPE WebKit OSR provider using the system runtime and dma-buf frames |
| `ui-widgets` | the generic retained control kit, its compiled default sheet and the in-crate gallery |
| `ui-i18n` | Fluent catalogs; message keys are compile-checked |
| `ui-color-hct` | HCT colour space, palettes, contrast solving |
| `ui-demo` | the runnable demo/example bootstrap |

`ui-widgets` also carries the in-crate `examples/gallery` page. The retired
`ui-gallery` crate is archived at `crates/_old/ui-gallery` and is no longer a
workspace member.

The MD3, Fluent and Glass control sets are independent projects at
`../ui-widgets-md3`, `../ui-widgets-fluent` and `../ui-widgets-glass`, relative
to the repository root. They are not framework workspace dependencies.

## Running

```bash
cargo build
cargo test --workspace --features ui-text-fontique/system
cargo run --release -p ui-widgets --example gallery
```

Graphical checks run inside a nested session (`../scripts/nested-session.sh`),
so they cannot disturb the compositor in use.

WPE WebKit is the default Linux WebView backend and uses the distribution
runtime and its installed helpers. On Arch Linux, install `wpewebkit`; the host
and gallery builds include WPE without naming a feature:

```sh
pacman -S wpewebkit
cargo build --release -p ui-host
```

`UI_WEBVIEW_BACKEND` defaults to `wpe`. See
[`crates/ui-webview-wpe/README.md`](crates/ui-webview-wpe/README.md) for the
package, relocatable-sysroot and current input limitations.

Windows uses the installed WebView2 Runtime through the optional dynamic loader
in `ui-platform-win32`. The former CEF compatibility provider is shelved and is
not part of the current build, default backend selection or acceptance plan.

## Documentation

`docs/src/` holds the design documents: the engine's working model, the layout
and text contracts, the control sets and their parity notes, and the platform
boundary. Start at [`../docs/src/SUMMARY.md`](../docs/src/SUMMARY.md).
