# WebView2 loader asset

`WebView2Loader-x64.dll` is the x64 loader from the Microsoft.Web.WebView2 NuGet
package, version `1.0.3650.58`. The version matches the vendored `webview2-com`
generated API. The loader is redistributable under `LICENSE.txt`; `NOTICE.txt`
carries the package's notices.

The Win32 backend embeds these bytes in `ui-platform-win32`. At runtime, the
framework installs the loader into its versioned local asset cache before loading
it with `LoadLibraryExW`. Applications do not copy, locate, or maintain this DLL.

`provenance.json` records the package URL, package and file hashes, and the local
verification used for an update. The DLL is unmodified.
