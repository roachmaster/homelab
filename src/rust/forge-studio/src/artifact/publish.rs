//! Publish and read verified preview zips on the artifact directory.

use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use super::limits::MAX_ARTIFACT;
use super::sign::sha256_hex;

const fn o_nofollow() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x0100
    }
    #[cfg(not(target_os = "macos"))]
    {
        0o400000
    }
}

pub fn publish(directory: &Path, content: &[u8]) -> Result<(String, i64), String> {
    use std::io::Write;
    let digest = sha256_hex(content);
    let destination = directory.join(format!("{digest}.zip"));
    let temporary = directory.join(format!(".forge-studio-{}.tmp", uuid::Uuid::new_v4()));
    {
        let mut options = std::fs::OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .custom_flags(o_nofollow());
        let mut file = options
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(content).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o640))
            .map_err(|error| error.to_string())?;
    }
    match std::fs::hard_link(&temporary, &destination) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if read_artifact(directory, &digest).is_none() {
                let _ = std::fs::remove_file(&temporary);
                return Err("stored artifact cannot be verified".to_string());
            }
        }
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(error.to_string());
        }
    }
    let _ = std::fs::remove_file(&temporary);
    let dir_file = std::fs::File::open(directory).map_err(|error| error.to_string())?;
    dir_file.sync_all().map_err(|error| error.to_string())?;
    Ok((digest, content.len() as i64))
}

pub fn read_artifact(directory: &Path, digest: &str) -> Option<Vec<u8>> {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).custom_flags(o_nofollow());
    let mut file = options.open(directory.join(format!("{digest}.zip"))).ok()?;
    let mut content = Vec::new();
    (&mut file)
        .take((MAX_ARTIFACT + 1) as u64)
        .read_to_end(&mut content)
        .ok()?;
    if content.len() > MAX_ARTIFACT || sha256_hex(&content) != digest {
        return None;
    }
    Some(content)
}
