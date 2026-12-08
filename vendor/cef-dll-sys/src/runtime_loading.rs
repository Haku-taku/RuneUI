// SPDX-License-Identifier: Apache-2.0 OR MIT
// Added by the UI framework vendor patch; see patches/series.

//! Linux runtime loading. Load once before any other CEF call, including string
//! allocation. The successful library and its complete function table never unload.

use crate::bindings::RuntimeApi;
use std::{
    ffi::CStr,
    fmt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

static LOADED: OnceLock<Loaded> = OnceLock::new();
static LOAD_LOCK: Mutex<()> = Mutex::new(());

struct Loaded {
    api: RuntimeApi,
    path: PathBuf,
    _library: libloading::Library,
}

#[derive(Debug)]
pub enum LoadError {
    InvalidPath,
    Io(std::io::Error),
    Library(libloading::Error),
    Incompatible { expected: String, actual: String },
    AlreadyLoaded(PathBuf),
    LockPoisoned,
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => formatter.write_str("CEF library path must be absolute"),
            Self::Io(error) => write!(formatter, "CEF library path: {error}"),
            Self::Library(error) => write!(formatter, "CEF library or symbol: {error}"),
            Self::Incompatible { expected, actual } => {
                write!(
                    formatter,
                    "incompatible CEF runtime: expected {expected}, got {actual}"
                )
            }
            Self::AlreadyLoaded(path) => {
                write!(formatter, "CEF already loaded from {}", path.display())
            }
            Self::LockPoisoned => formatter.write_str("CEF loader lock poisoned"),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Library(error) => Some(error),
            _ => None,
        }
    }
}

impl From<libloading::Error> for LoadError {
    fn from(error: libloading::Error) -> Self {
        Self::Library(error)
    }
}

/// Load a matching CEF runtime without a link-time dependency on libcef.
/// Failed attempts leave no published table and may be retried. A different
/// library cannot replace a successful load, even after CEF shutdown.
///
/// # Safety
/// The path must identify a trusted native CEF library. Its constructors and
/// exported functions execute native code. Call before any other CEF operation.
pub unsafe fn load_library(path: &Path) -> Result<&'static Path, LoadError> {
    if !path.is_absolute() {
        return Err(LoadError::InvalidPath);
    }
    let path = path.canonicalize().map_err(LoadError::Io)?;
    let _guard = LOAD_LOCK.lock().map_err(|_| LoadError::LockPoisoned)?;
    if let Some(loaded) = LOADED.get() {
        return if loaded.path == path {
            Ok(&loaded.path)
        } else {
            Err(LoadError::AlreadyLoaded(loaded.path.clone()))
        };
    }
    // SAFETY: the caller trusts the file; RTLD_NOW rejects unresolved dependencies before publication.
    let library: libloading::Library = unsafe {
        libloading::os::unix::Library::open(
            Some(&path),
            libloading::os::unix::RTLD_NOW | libloading::os::unix::RTLD_LOCAL,
        )?
    }
    .into();
    // SAFETY: cef_version_info is the stable CEF version entry point, independent of struct layouts.
    let version =
        unsafe { library.get::<unsafe extern "C" fn(i32) -> i32>(b"cef_version_info\0")? };
    let expected = [
        crate::CEF_VERSION_MAJOR,
        crate::CEF_VERSION_MINOR,
        crate::CEF_VERSION_PATCH,
    ];
    // SAFETY: these indices are defined by cef_version_info.h; the library is still owned here.
    let actual = unsafe { [version(0), version(1), version(2)] };
    if actual != expected {
        return Err(LoadError::Incompatible {
            expected: format!("version {expected:?}"),
            actual: format!("version {actual:?}"),
        });
    }
    // SAFETY: the version matches; resolve every generated signature before exposing any wrapper.
    let api = unsafe { RuntimeApi::resolve(&library)? };
    // Bindgen uses the experimental header surface; pin its hash rather than selecting an older ABI.
    let expected_hash = c"07f10587c4b38746a5ca0447b8aafd437d9d893c";
    // SAFETY: the resolved API is owned by library, and cef_api_hash returns a static C string or null.
    let hash = unsafe { (api.cef_api_hash)(crate::CEF_API_VERSION, 0) };
    let actual_hash = if hash.is_null() {
        None
    } else {
        // SAFETY: the CEF contract above guarantees a terminated, library-owned string.
        Some(unsafe { CStr::from_ptr(hash) })
    };
    if actual_hash != Some(expected_hash) {
        return Err(LoadError::Incompatible {
            expected: format!(
                "API {} hash {}",
                crate::CEF_API_VERSION,
                expected_hash.to_string_lossy()
            ),
            actual: actual_hash.map_or_else(
                || "null hash".into(),
                |hash| hash.to_string_lossy().into_owned(),
            ),
        });
    }
    let loaded = LOADED.get_or_init(|| Loaded {
        api,
        path,
        _library: library,
    });
    Ok(&loaded.path)
}

pub(crate) fn api() -> &'static RuntimeApi {
    match LOADED.get() {
        Some(loaded) => &loaded.api,
        None => panic!("load_library must succeed before any CEF operation"),
    }
}
