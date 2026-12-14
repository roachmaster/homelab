//! Commit a group-readable request only after its exact verifier input is durable.
//! Older submitters could stop with a prefix of candidate.bundle in place.
use super::{effective_uid, O_NOFOLLOW, O_NONBLOCK};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

/// Compare on a single descriptor. An interrupted old-format bundle may be
/// resumed only when its complete contents are a prefix of the frozen source.
fn compare(
    path: &Path,
    expected: &[u8],
    group: u32,
    unfinished: bool,
) -> io::Result<Option<usize>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != effective_uid()
        || meta.nlink() != 1
        || meta.len() > expected.len() as u64
    {
        return Err(invalid("Unsafe or conflicting CI submission file"));
    }
    let starting_empty = unfinished && meta.len() == 0 && meta.mode() & !0o440 & 0o7777 == 0;
    if !starting_empty && (meta.gid() != group || meta.mode() & 0o7777 != 0o440) {
        return Err(invalid("Unsafe verifier input group or mode"));
    }
    let mut offset = 0;
    let mut buffer = [0; 32768];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if expected.get(offset..offset + n) != Some(&buffer[..n]) {
            return Err(invalid("CI submission identity conflict"));
        }
        offset += n;
    }
    file.sync_all()?;
    Ok(Some(offset))
}

/// Only the submitter can write the locked action directory. The temporary
/// name is never visible to the verifier as either of its final inputs.
fn replace(dir: &Path, name: &str, bytes: &[u8], group: u32) -> io::Result<()> {
    let tmp = dir.join(".forge-packet-next");
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&tmp)?;
    fchown(&file, None, Some(group))?;
    file.set_permissions(Permissions::from_mode(0o440))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    if name == "request.json" {
        // Create-only, even if another submitter has just committed a packet.
        fs::hard_link(&tmp, dir.join(name))?;
        return fs::remove_file(tmp);
    }
    fs::rename(tmp, dir.join(name))
}

/// Clear the second name left by a crash during an immutable manifest commit.
fn finish_link(dir: &Path) -> io::Result<()> {
    let tmp = dir.join(".forge-packet-next");
    let metadata = |p: &Path| match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    if let (Some(a), Some(b)) = (metadata(&tmp)?, metadata(&dir.join("request.json"))?) {
        if a.is_file()
            && a.nlink() == 2
            && a.uid() == effective_uid()
            && (a.dev(), a.ino()) == (b.dev(), b.ino())
        {
            fs::remove_file(tmp)?;
        }
    }
    Ok(())
}

struct DirectoryLock<'a>(&'a File);
impl Drop for DirectoryLock<'_> {
    fn drop(&mut self) {
        // A parallel fork can hold a duplicate descriptor until its exec.
        let _ = self.0.unlock();
    }
}

fn open_packet_directory(dir: &Path) -> io::Result<File> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(dir)?;
    let meta = directory.metadata()?;
    if !meta.is_dir() || meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
        return Err(invalid("Unsafe CI submission"));
    }
    Ok(directory)
}

/// Read the exact committed request under the same lock used by the packet writer.
/// Recover the second hard link that a submitter may have left during commit.
pub(crate) fn read_committed(dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let directory = match open_packet_directory(dir) {
        Ok(directory) => directory,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    directory.try_lock().map_err(io::Error::from)?;
    let _lock = DirectoryLock(&directory);
    finish_link(dir)?;
    let path = dir.join("request.json");
    match fs::symlink_metadata(&path) {
        Ok(_) => super::read_private(&path, 65536, Some(effective_uid()))
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn publish(dir: &Path, group: u32, bundle: &[u8], request: &[u8]) -> io::Result<()> {
    if bundle.is_empty()
        || bundle.len() > 128 * 1024 * 1024
        || request.is_empty()
        || request.len() > 65536
    {
        return Err(invalid("Invalid verifier packet bounds"));
    }
    let parent = dir
        .parent()
        .ok_or_else(|| invalid("Invalid verifier spool"))?;
    if !dir.is_absolute() || !matches!(fs::canonicalize(parent),Ok(actual) if actual==parent) {
        return Err(invalid("Unsafe verifier spool path"));
    }
    let spool = File::open(parent)?;
    let root = spool.metadata()?;
    if !root.is_dir() || root.uid() != effective_uid() || root.mode() & 0o022 != 0 {
        return Err(invalid("Unsafe verifier spool owner or permissions"));
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let directory = open_packet_directory(dir)?;
    directory.try_lock().map_err(io::Error::from)?;
    let _lock = DirectoryLock(&directory);
    finish_link(dir)?;
    fchown(&directory, None, Some(group))?;
    directory.set_permissions(Permissions::from_mode(0o750))?;
    let committed = compare(&dir.join("request.json"), request, group, false)?;
    if committed.is_some_and(|n| n != request.len()) {
        return Err(invalid("CI submission identity conflict"));
    }
    if compare(
        &dir.join("candidate.bundle"),
        bundle,
        group,
        committed.is_none(),
    )? != Some(bundle.len())
    {
        if committed.is_some() {
            return Err(invalid("Committed verifier bundle differs from request"));
        }
        replace(dir, "candidate.bundle", bundle, group)?;
    }
    directory.sync_all()?;
    if committed.is_none() {
        replace(dir, "request.json", request, group)?;
    }
    directory.sync_all()?;
    spool.sync_all()
}
