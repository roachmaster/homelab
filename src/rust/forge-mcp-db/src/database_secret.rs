//! Load PostgreSQL credentials from mounted private files for every connection.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

pub(crate) fn password(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || info.permissions().mode() & 0o027 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "database password file must be private",
        ));
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 4096 || bytes.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid database password file",
        ));
    }
    Ok(bytes)
}
