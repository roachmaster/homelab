//! Durable, create-only publication of a directory prepared by its sole writer.
#[cfg(any(
    test,
    feature = "test-doubles",
    all(target_os = "linux", target_env = "gnu")
))]
use super::types::valid_protected_report_path;
use super::types::FsError;
use std::path::Path;

#[cfg(any(
    test,
    feature = "test-doubles",
    all(target_os = "linux", target_env = "gnu")
))]
pub(super) fn siblings(from: &Path, to: &Path) -> bool {
    valid_protected_report_path(from)
        && valid_protected_report_path(to)
        && from.parent() == to.parent()
        && from != to
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
use std::{
    fs::File,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn durable_tree(path: &Path, remaining: &mut usize, depth: usize) -> io::Result<()> {
    if depth > 16 || *remaining == 0 {
        return Err(io::Error::other("release tree exceeds limit"));
    }
    *remaining -= 1;
    let options = nix::fcntl::OFlag::O_NOFOLLOW
        | nix::fcntl::OFlag::O_NONBLOCK
        | nix::fcntl::OFlag::O_CLOEXEC;
    let metadata = std::fs::symlink_metadata(path)?;
    if !(metadata.is_file() && metadata.nlink() == 1 || metadata.is_dir()) {
        return Err(io::Error::other(
            "release contains an aliased or special file",
        ));
    }
    let file = File::options()
        .read(true)
        .custom_flags(options.bits())
        .open(path)?;
    let actual = file.metadata()?;
    if (actual.dev(), actual.ino()) != (metadata.dev(), metadata.ino()) {
        return Err(io::Error::other("staged entry changed"));
    }
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path)? {
            durable_tree(&entry?.path(), remaining, depth + 1)?;
        }
    }
    file.sync_all()
}
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(super) fn publish(from: &Path, to: &Path) -> Result<(), FsError> {
    use nix::fcntl::{renameat2, RenameFlags};
    if !siblings(from, to) || !std::fs::symlink_metadata(from).is_ok_and(|m| m.is_dir()) {
        return Err(FsError::Io(
            "expected sibling directories for immutable publication".into(),
        ));
    }
    let parent = File::options()
        .read(true)
        .custom_flags((nix::fcntl::OFlag::O_DIRECTORY | nix::fcntl::OFlag::O_NOFOLLOW).bits())
        .open(from.parent().unwrap())
        .map_err(|e| FsError::Io(e.to_string()))?;
    durable_tree(from, &mut 4096, 0).map_err(|e| FsError::Io(e.to_string()))?;
    renameat2(
        &parent,
        from.file_name().unwrap(),
        &parent,
        to.file_name().unwrap(),
        RenameFlags::RENAME_NOREPLACE,
    )
    .map_err(|e| FsError::Io(format!("publish immutable directory: {e}")))?;
    parent
        .sync_all()
        .map_err(|e| FsError::Io(format!("flush published directory: {e}")))
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(super) fn publish(_: &Path, _: &Path) -> Result<(), FsError> {
    Err(FsError::Io(
        "atomic immutable directory publication is unavailable".into(),
    ))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(super) fn confirm(path: &Path) -> Result<(), FsError> {
    if !valid_protected_report_path(path)
        || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
    {
        return Err(FsError::Io("expected a published directory".into()));
    }
    durable_tree(path, &mut 4096, 0).map_err(|e| FsError::Io(e.to_string()))?;
    File::options()
        .read(true)
        .custom_flags((nix::fcntl::OFlag::O_DIRECTORY | nix::fcntl::OFlag::O_NOFOLLOW).bits())
        .open(path.parent().unwrap())
        .and_then(|f| f.sync_all())
        .map_err(|e| FsError::Io(format!("confirm published directory: {e}")))
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(super) fn confirm(_: &Path) -> Result<(), FsError> {
    Err(FsError::Io("directory confirmation unavailable".into()))
}
