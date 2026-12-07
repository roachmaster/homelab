//! Atomic unit-file reads and writes.
//!
//! Reads refuse symlinks. Writes replace a unit file via a temporary
//! sibling, or delete it when the contents are absent.

use super::{error, ServiceError};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Read a unit file with the symlink/regular-file discipline;
/// Ok(None) when absent (read_file in services.py).
pub fn read_file(path: &Path) -> Result<Option<(Vec<u8>, u32)>, ServiceError> {
    if path.is_symlink() || path.parent().map(Path::is_symlink).unwrap_or(false) {
        return Err(error(format!(
            "Expected a regular unit file at {}.",
            path.display()
        )));
    }
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(io) if io.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(io) => return Err(error(io.to_string())),
    };
    if !metadata.is_file() {
        return Err(error(format!(
            "Expected a regular unit file at {}.",
            path.display()
        )));
    }
    let data = std::fs::read(path).map_err(|io| error(io.to_string()))?;
    Ok(Some((data, metadata.permissions().mode() & 0o7777)))
}

/// Write (or delete, for None) a unit file atomically (write_file).
pub fn write_file(path: &Path, contents: Option<&(Vec<u8>, u32)>) -> Result<(), ServiceError> {
    match contents {
        None => {
            let _ = std::fs::remove_file(path);
            Ok(())
        }
        Some((data, mode)) => {
            let parent = path.parent().ok_or_else(|| error("No parent directory"))?;
            std::fs::create_dir_all(parent).map_err(|io| error(io.to_string()))?;
            let temporary = parent.join(format!(".forge-services-{}", std::process::id()));
            let result = (|| -> Result<(), ServiceError> {
                std::fs::write(&temporary, data).map_err(|io| error(io.to_string()))?;
                std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(*mode))
                    .map_err(|io| error(io.to_string()))?;
                let file = std::fs::File::open(&temporary).map_err(|io| error(io.to_string()))?;
                file.sync_all().map_err(|io| error(io.to_string()))?;
                std::fs::rename(&temporary, path).map_err(|io| error(io.to_string()))?;
                Ok(())
            })();
            let _ = std::fs::remove_file(&temporary);
            result
        }
    }
}
