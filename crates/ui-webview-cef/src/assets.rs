//! Discovery and packaging for the CEF binary runtime.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

use super::runtime_manifest::{REQUIRED_FILES, REQUIRED_LOCALE};

/// The version selected by the vendored `cef-dll-sys` bindings.
pub const CEF_RUNTIME_VERSION: &str = "158.0.7";
/// The crate version that carries the selected bindings.
pub const CEF_PACKAGE_VERSION: &str = "158.1.0+158.0.7";

const LICENSE_FILES: &[&str] = &["LICENSE.txt", "CREDITS.html"];
const BUNDLE_MANIFEST: &str = "bundle.json";

#[derive(Debug)]
pub enum AssetError {
    Invalid(String),
    CurrentExecutable(io::Error),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => formatter.write_str(reason),
            Self::CurrentExecutable(source) => {
                write!(
                    formatter,
                    "could not locate the current executable: {source}"
                )
            }
            Self::Io {
                operation,
                path,
                source,
            } => write!(
                formatter,
                "could not {operation} {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for AssetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Invalid(_) => None,
            Self::CurrentExecutable(source) => Some(source),
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// A validated CEF runtime directory.
#[derive(Clone, Debug)]
pub struct RuntimeAssets {
    root: PathBuf,
    library: PathBuf,
    locales: PathBuf,
    license_root: Option<PathBuf>,
}

impl RuntimeAssets {
    /// Validate a CEF package root or its `Release` directory.
    pub fn validate(root: impl AsRef<Path>) -> Result<Self, AssetError> {
        let requested = root.as_ref();
        let root = runtime_directory(requested).ok_or_else(|| {
            AssetError::Invalid(format!(
                "{} does not contain a complete CEF runtime: {}",
                requested.display(),
                REQUIRED_FILES.join(", ")
            ))
        })?;
        let root = fs::canonicalize(&root).map_err(|source| AssetError::Io {
            operation: "resolve",
            path: root,
            source,
        })?;
        for file in REQUIRED_FILES {
            let path = root.join(file);
            if !path.is_file() {
                return Err(AssetError::Invalid(format!(
                    "CEF runtime file is missing: {}",
                    path.display()
                )));
            }
        }
        let locales = root.join("locales");
        if !locales.join("en-US.pak").is_file() {
            return Err(AssetError::Invalid(format!(
                "CEF locale data is missing: {}",
                root.join(REQUIRED_LOCALE).display()
            )));
        }
        let license_root = license_directory(&root);
        Ok(Self {
            library: root.join("libcef.so"),
            locales,
            license_root,
            root,
        })
    }

    /// Find the runtime without requiring application code to know CEF's layout.
    pub fn discover() -> Result<Self, AssetError> {
        let executable = std::env::current_exe().map_err(AssetError::CurrentExecutable)?;
        let directory = executable.parent().ok_or_else(|| {
            AssetError::Invalid(format!(
                "executable has no parent directory: {}",
                executable.display()
            ))
        })?;

        for variable in ["UI_WEBVIEW_CEF_RESOURCES", "UI_WEBVIEW_CEF_ROOT"] {
            if let Some(root) = std::env::var_os(variable) {
                return Self::validate(root).map_err(|error| {
                    AssetError::Invalid(format!(
                        "{variable} does not name a usable CEF runtime: {error}"
                    ))
                });
            }
        }
        let mut searched = Vec::new();
        if let Some(root) = option_env!("UI_WEBVIEW_CEF_BUILD_ROOT") {
            searched.push(PathBuf::from(root));
        }
        searched.extend([
            directory.to_path_buf(),
            directory.join("cef"),
            directory.join("cef-runtime"),
        ]);
        if let Some(parent) = directory.parent() {
            searched.extend([
                parent.to_path_buf(),
                parent.join("cef"),
                parent.join("cef-runtime"),
            ]);
        }
        if let Some(data) = data_directory() {
            searched.extend([
                data.join("ui/webview-cef"),
                data.join("ui/webview-cef/runtime"),
            ]);
        }
        // Misses are expected for candidate roots; the final error lists the complete search.
        for root in &searched {
            if let Ok(assets) = Self::validate(root) {
                return Ok(assets);
            }
        }
        Err(AssetError::Invalid(format!(
            "CEF {CEF_RUNTIME_VERSION} runtime was not found; set UI_WEBVIEW_CEF_ROOT. Searched: {}",
            searched
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn library(&self) -> &Path {
        &self.library
    }

    pub fn locales(&self) -> &Path {
        &self.locales
    }
}

#[derive(Clone, Debug)]
pub struct BundleReport {
    pub root: PathBuf,
    pub files: usize,
    pub bytes: u64,
}

/// Copy a complete CEF runtime and its notices into a deployable directory.
///
/// This is an explicit packaging step. Cargo builds only record the source root,
/// so normal builds do not copy the browser distribution into their caches.
pub fn bundle(
    source: impl AsRef<Path>,
    output: impl AsRef<Path>,
) -> Result<BundleReport, AssetError> {
    let runtime = RuntimeAssets::validate(source)?;
    let license_root = runtime.license_root.as_ref().ok_or_else(|| {
        AssetError::Invalid(format!(
            "CEF notices are missing; expected {} beside the runtime or its package root",
            LICENSE_FILES.join(" and ")
        ))
    })?;
    for file in LICENSE_FILES {
        let path = license_root.join(file);
        if !path.is_file() {
            return Err(AssetError::Invalid(format!(
                "CEF redistribution notice is missing: {}",
                path.display()
            )));
        }
    }

    let requested = output.as_ref();
    let name = requested.file_name().ok_or_else(|| {
        AssetError::Invalid(format!(
            "bundle output needs a directory name: {}",
            requested.display()
        ))
    })?;
    let parent = requested
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| AssetError::Io {
        operation: "create bundle parent",
        path: parent.to_path_buf(),
        source,
    })?;
    let parent = fs::canonicalize(parent).map_err(|source| AssetError::Io {
        operation: "resolve bundle parent",
        path: parent.to_path_buf(),
        source,
    })?;
    let destination = parent.join(name);
    ensure_absent(&destination)?;

    let mut staging = None;
    for attempt in 0..100u32 {
        let candidate = parent.join(format!(
            ".ui-webview-cef-bundle-{}-{attempt}",
            process::id()
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => {
                staging = Some(candidate);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(AssetError::Io {
                    operation: "create staging directory",
                    path: candidate,
                    source,
                });
            }
        }
    }
    let staging = staging.ok_or_else(|| {
        AssetError::Invalid(format!(
            "could not allocate a staging directory beside {}",
            destination.display()
        ))
    })?;

    let result = materialize(&runtime, license_root, &staging).and_then(|report| {
        fs::rename(&staging, &destination).map_err(|source| AssetError::Io {
            operation: "publish bundle at",
            path: destination.clone(),
            source,
        })?;
        Ok(BundleReport {
            root: destination.clone(),
            ..report
        })
    });
    if result.is_err()
        && let Err(error) = fs::remove_dir_all(&staging)
    {
        eprintln!(
            "ui-webview-cef-assets: could not remove staging directory {}: {error}",
            staging.display()
        );
    }
    result
}

fn materialize(
    runtime: &RuntimeAssets,
    license_root: &Path,
    staging: &Path,
) -> Result<BundleReport, AssetError> {
    copy_directory_contents(runtime.root(), staging)?;
    for file in LICENSE_FILES {
        copy_file(&license_root.join(file), &staging.join(file))?;
    }
    let readme = license_root.join("README.txt");
    if readme.is_file() {
        copy_file(&readme, &staging.join("README.txt"))?;
    }
    let files = collect_files(staging)?;
    let bytes = files.iter().try_fold(0u64, |total, file| {
        total.checked_add(file.size).ok_or_else(|| {
            AssetError::Invalid("CEF bundle size exceeds the supported range".into())
        })
    })?;
    write_manifest(staging, &files, bytes)?;
    Ok(BundleReport {
        root: staging.to_path_buf(),
        files: files.len(),
        bytes,
    })
}

fn runtime_directory(root: &Path) -> Option<PathBuf> {
    [root.to_path_buf(), root.join("Release")]
        .into_iter()
        .find(|candidate| {
            REQUIRED_FILES
                .iter()
                .all(|file| candidate.join(file).is_file())
                && candidate.join(REQUIRED_LOCALE).is_file()
        })
}

fn license_directory(runtime: &Path) -> Option<PathBuf> {
    if LICENSE_FILES
        .iter()
        .all(|file| runtime.join(file).is_file())
    {
        return Some(runtime.to_path_buf());
    }
    let parent = runtime.parent()?;
    LICENSE_FILES
        .iter()
        .all(|file| parent.join(file).is_file())
        .then(|| parent.to_path_buf())
}

fn data_directory() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
}

fn ensure_absent(path: &Path) -> Result<(), AssetError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(AssetError::Invalid(format!(
            "bundle output already exists: {}",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AssetError::Io {
            operation: "inspect bundle output",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn copy_directory_contents(source: &Path, destination: &Path) -> Result<(), AssetError> {
    let mut entries = fs::read_dir(source)
        .map_err(|source_error| AssetError::Io {
            operation: "read CEF runtime directory",
            path: source.to_path_buf(),
            source: source_error,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source_error| AssetError::Io {
            operation: "read CEF runtime entry",
            path: source.to_path_buf(),
            source: source_error,
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name() == BUNDLE_MANIFEST {
            continue;
        }
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let kind = entry.file_type().map_err(|source| AssetError::Io {
            operation: "inspect CEF runtime entry",
            path: from.clone(),
            source,
        })?;
        if kind.is_dir() {
            fs::create_dir(&to).map_err(|source| AssetError::Io {
                operation: "create bundle directory",
                path: to.clone(),
                source,
            })?;
            copy_directory_contents(&from, &to)?;
        } else if kind.is_file() {
            copy_file(&from, &to)?;
        } else {
            return Err(AssetError::Invalid(format!(
                "CEF runtime contains an unsupported link or special file: {}",
                from.display()
            )));
        }
    }
    Ok(())
}

fn copy_file(source: &Path, destination: &Path) -> Result<(), AssetError> {
    fs::copy(source, destination)
        .map(|_| ())
        .map_err(|source_error| AssetError::Io {
            operation: "copy CEF asset",
            path: source.to_path_buf(),
            source: source_error,
        })
}

struct BundleFile {
    path: String,
    size: u64,
}

fn collect_files(root: &Path) -> Result<Vec<BundleFile>, AssetError> {
    fn visit(root: &Path, directory: &Path, files: &mut Vec<BundleFile>) -> Result<(), AssetError> {
        let mut entries = fs::read_dir(directory)
            .map_err(|source| AssetError::Io {
                operation: "read bundle directory",
                path: directory.to_path_buf(),
                source,
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| AssetError::Io {
                operation: "read bundle entry",
                path: directory.to_path_buf(),
                source,
            })?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let relative = path.strip_prefix(root).map_err(|error| {
                AssetError::Invalid(format!(
                    "could not express {} relative to {}: {error}",
                    path.display(),
                    root.display()
                ))
            })?;
            let kind = entry.file_type().map_err(|source| AssetError::Io {
                operation: "inspect bundle entry",
                path: path.clone(),
                source,
            })?;
            if kind.is_dir() {
                visit(root, &path, files)?;
            } else if kind.is_file() {
                let size = entry
                    .metadata()
                    .map_err(|source| AssetError::Io {
                        operation: "inspect bundle file",
                        path: path.clone(),
                        source,
                    })?
                    .len();
                let path = relative
                    .to_str()
                    .ok_or_else(|| {
                        AssetError::Invalid(format!(
                            "bundle path is not UTF-8: {}",
                            relative.display()
                        ))
                    })?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                files.push(BundleFile { path, size });
            } else {
                return Err(AssetError::Invalid(format!(
                    "bundle contains an unsupported link or special file: {}",
                    path.display()
                )));
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    visit(root, root, &mut files)?;
    Ok(files)
}

fn write_manifest(root: &Path, files: &[BundleFile], bytes: u64) -> Result<(), AssetError> {
    let mut manifest = format!(
        "{{\n  \"schema\": 1,\n  \"package_version\": \"{}\",\n  \"cef_version\": \"{}\",\n  \"bytes\": {},\n  \"files\": [\n",
        CEF_PACKAGE_VERSION, CEF_RUNTIME_VERSION, bytes
    );
    for (index, file) in files.iter().enumerate() {
        manifest.push_str(&format!(
            "    {{\"path\": \"{}\", \"size\": {}}}{}\n",
            json_string(&file.path),
            file.size,
            if index + 1 == files.len() { "" } else { "," }
        ));
    }
    manifest.push_str("  ]\n}\n");
    let path = root.join(BUNDLE_MANIFEST);
    fs::write(&path, manifest).map_err(|source| AssetError::Io {
        operation: "write bundle manifest",
        path,
        source,
    })
}

fn json_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0c}' => escaped.push_str("\\f"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character < '\u{20}' => {
                escaped.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            character => escaped.push(character),
        }
    }
    escaped
}
