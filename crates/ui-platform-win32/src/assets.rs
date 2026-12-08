//! Framework-owned native assets, embedded at build time and materialized on demand.

use std::path::{Path, PathBuf};

/// One versioned native file carried by a platform backend.
pub(crate) struct FrameworkAsset {
    pub provider: &'static str,
    pub version: &'static str,
    pub name: &'static str,
    pub bytes: &'static [u8],
}

impl FrameworkAsset {
    /// Return the asset from the framework cache, replacing a stale or modified copy.
    pub(crate) fn materialize(&self) -> Result<PathBuf, String> {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| String::from("LOCALAPPDATA is unavailable"))?;
        let directory = asset_directory(&local, self);
        std::fs::create_dir_all(&directory).map_err(|error| {
            format!(
                "create framework asset directory {}: {error}",
                directory.display()
            )
        })?;
        let path = directory.join(self.name);
        if std::fs::read(&path).is_ok_and(|current| current == self.bytes) {
            return Ok(path);
        }

        let temporary = directory.join(format!(".{}.{}.tmp", self.name, std::process::id()));
        std::fs::write(&temporary, self.bytes)
            .map_err(|error| format!("write framework asset {}: {error}", temporary.display()))?;
        if let Err(error) = std::fs::rename(&temporary, &path) {
            if let Err(cleanup) = std::fs::remove_file(&temporary) {
                log::warn!(
                    "ui-platform-win32: clean temporary framework asset {}: {cleanup}",
                    temporary.display()
                );
            }
            return Err(format!(
                "install framework asset {}: {error}",
                path.display()
            ));
        }
        let installed = std::fs::read(&path)
            .map_err(|error| format!("verify framework asset {}: {error}", path.display()))?;
        if installed != self.bytes {
            return Err(format!(
                "framework asset {} did not retain its embedded bytes",
                path.display()
            ));
        }
        Ok(path)
    }
}

fn asset_directory(local: &Path, asset: &FrameworkAsset) -> PathBuf {
    local
        .join("UI")
        .join("assets")
        .join(asset.provider)
        .join(asset.version)
}
