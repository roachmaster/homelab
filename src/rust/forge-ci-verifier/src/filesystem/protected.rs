//! Bounded no-follow file access and durable protected writes. Inputs are captured
//! before an untrusted UID starts; outputs are read only after UID quiescence.
use nix::fcntl::OFlag;
use nix::unistd::{chown, Gid, Uid};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path};

pub(crate) fn canonical(value: &serde_json::Value) -> Vec<u8> {
    fn sorted(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                serde_json::Value::Object(
                    entries
                        .into_iter()
                        .map(|(k, v)| (k.clone(), sorted(v)))
                        .collect(),
                )
            }
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.iter().map(sorted).collect())
            }
            scalar => scalar.clone(),
        }
    }
    serde_json::to_vec(&sorted(value)).expect("JSON Value serialization is infallible")
}
pub(crate) fn digest(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}

pub(crate) fn identity(
    m: &fs::Metadata,
) -> (u64, u64, u64, u32, u32, u32, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.uid(),
        m.gid(),
        m.mode(),
        m.nlink(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

pub(crate) fn directory(path: &Path, owner: u32) -> Result<(), String> {
    let m = fs::symlink_metadata(path).map_err(|_| "directory_unavailable")?;
    if !m.is_dir() || m.uid() != owner || m.mode() & 0o022 != 0 {
        return Err("unsafe_directory".into());
    }
    Ok(())
}

/// Reject every symlink component, including intermediate directories. This is
/// paired with owner-only writable roots and post-quiescence output acquisition.
pub(crate) fn no_symlink_components(path: &Path) -> Result<(), String> {
    let mut current = std::path::PathBuf::new();
    for part in path.components() {
        if matches!(part, Component::ParentDir | Component::CurDir) {
            return Err("unsafe_path".into());
        }
        current.push(part);
        if fs::symlink_metadata(&current)
            .map_err(|_| "path_unavailable")?
            .file_type()
            .is_symlink()
        {
            return Err("symlink_path".into());
        }
    }
    Ok(())
}

pub(crate) fn read_owned(path: &Path, owner: u32, maximum: usize) -> Result<Vec<u8>, String> {
    no_symlink_components(path)?;
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC).bits())
        .open(path)
        .map_err(|_| "file_unavailable")?;
    let before = f.metadata().map_err(|_| "file_unavailable")?;
    if !before.is_file()
        || before.uid() != owner
        || before.mode() & 0o022 != 0
        || before.nlink() != 1
        || before.len() > maximum as u64
    {
        return Err("unsafe_file".into());
    }
    let mut raw = Vec::new();
    (&mut f)
        .take(maximum as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "file_read_failed")?;
    let after = f.metadata().map_err(|_| "file_unavailable")?;
    let named = fs::symlink_metadata(path).map_err(|_| "file_unavailable")?;
    if raw.len() as u64 != before.len()
        || raw.len() > maximum
        || identity(&before) != identity(&after)
        || identity(&before) != identity(&named)
    {
        return Err("file_changed".into());
    }
    Ok(raw)
}

pub(crate) fn new_file(path: &Path, owner: u32, group: u32, mode: u32) -> Result<File, String> {
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC).bits())
        .open(path)
        .map_err(|_| "protected_create_failed")?;
    chown(path, Some(Uid::from_raw(owner)), Some(Gid::from_raw(group)))
        .map_err(|_| "protected_owner_failed")?;
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|_| "protected_mode_failed")?;
    Ok(file)
}

pub(crate) fn sync_dir(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|_| "directory_sync_failed".into())
}

pub(crate) fn write_new(
    path: &Path,
    raw: &[u8],
    owner: u32,
    group: u32,
    mode: u32,
) -> Result<(), String> {
    let mut f = new_file(path, owner, group, mode)?;
    f.write_all(raw)
        .and_then(|_| f.sync_all())
        .map_err(|_| "protected_write_failed".into())
}

pub(crate) fn atomic_json(
    path: &Path,
    value: &serde_json::Value,
    owner: u32,
    group: u32,
) -> Result<(), String> {
    let mut raw = canonical(value);
    raw.push(b'\n');
    atomic_bytes(path, &raw, owner, group)
}

/// Publish exact reporter bytes durably with the same ownership checks as a receipt.
pub(crate) fn atomic_bytes(path: &Path, raw: &[u8], owner: u32, group: u32) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.new", uuid::Uuid::new_v4()));
    write_new(&tmp, raw, owner, group, 0o640)?;
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file() || m.uid() != owner || m.nlink() != 1)
    {
        let _ = fs::remove_file(&tmp);
        return Err("unsafe_receipt_destination".into());
    }
    fs::rename(&tmp, path).map_err(|_| "receipt_publish_failed")?;
    sync_dir(path.parent().ok_or("receipt_parent_missing")?)
}

#[cfg(target_os = "linux")]
fn rename_no_replace(parent: &Path, pending: &str, name: &str) -> Result<bool, &'static str> {
    use nix::{
        errno::Errno,
        fcntl::{renameat2, RenameFlags},
    };
    let dir = File::open(parent).map_err(|_| "release_directory_unavailable")?;
    match renameat2(&dir, pending, &dir, name, RenameFlags::RENAME_NOREPLACE) {
        Ok(()) => Ok(true),
        Err(Errno::EEXIST) => Ok(false),
        Err(_) => Err("release_input_publish_failed"),
    }
}

#[cfg(not(target_os = "linux"))]
fn rename_no_replace(parent: &Path, pending: &str, name: &str) -> Result<bool, &'static str> {
    match fs::hard_link(parent.join(pending), parent.join(name)) {
        Ok(()) => {
            let _ = fs::remove_file(parent.join(pending));
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) => Err("release_input_publish_failed"),
    }
}

/// Publish under an exclusive final name. A concurrent or interrupted writer
/// may have installed these exact bytes; a different inventory is a conflict.
pub(crate) fn publish_immutable(
    parent: &Path,
    name: &str,
    raw: &[u8],
    reader: u32,
) -> Result<(), String> {
    let owner = nix::unistd::geteuid().as_raw();
    no_symlink_components(parent)?;
    directory(parent, owner)?;
    let pending = format!(".release-inputs-{}", uuid::Uuid::new_v4());
    let temporary = parent.join(&pending);
    write_new(&temporary, raw, owner, reader, 0o440)?;
    let outcome = rename_no_replace(parent, &pending, name);
    if !matches!(outcome, Ok(true)) {
        fs::remove_file(&temporary).map_err(|_| "release_stage_cleanup_failed")?;
    }
    match outcome {
        Ok(true) => (),
        Ok(false) if read_owned(&parent.join(name), owner, raw.len())? == raw => (),
        Ok(false) => return Err("release_input_replay_changed".into()),
        Err(code) => return Err(code.into()),
    }
    sync_dir(parent)
}

#[cfg(test)]
#[path = "tests/protected.rs"]
mod tests;
