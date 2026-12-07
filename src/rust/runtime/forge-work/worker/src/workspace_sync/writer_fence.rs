//! Keep a process lock on the writer-only evidence volume. Index cleanup requires
//! the immediate predecessor's database grant and the pre-operation file identity.
use super::Assignment;
use crate::worker::native_auth::open_directory;
use nix::errno::Errno;
use nix::fcntl::{openat, renameat, AtFlags, OFlag};
use nix::sys::stat::{fstat, fstatat, Mode, SFlag};
use nix::unistd::{fsync, geteuid, unlinkat, UnlinkatFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::OwnedFd,
    path::Path,
};
use uuid::Uuid;

const ACTIVE: &str = "checkout-writer.json";
const NEXT: &str = "checkout-writer.next";

#[cfg(target_os = "macos")]
fn device_id(raw: i32) -> u64 {
    u64::from(raw.cast_unsigned())
}

#[cfg(not(target_os = "macos"))]
fn device_id(raw: u64) -> u64 {
    raw
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriterRole {
    Task,
    Sync,
    Repair,
    Coverage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriterIdentity {
    pub generation: i64,
    pub lease: Uuid,
    pub job_uid: Uuid,
    pub pod_uid: Uuid,
}
impl WriterIdentity {
    pub fn precedes(&self, next: &Self) -> bool {
        let ids = [
            self.lease,
            self.job_uid,
            self.pod_uid,
            next.lease,
            next.job_uid,
            next.pod_uid,
        ];
        self.generation > 0
            && self.generation < next.generation
            && ids
                .iter()
                .enumerate()
                .all(|(i, id)| !id.is_nil() && !ids[..i].contains(id))
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    writer: WriterIdentity,
    assignment: Assignment,
    device: u64,
    inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rebase_source: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<WriterRole>,
}

/// The kernel drops the exclusive lock on process exit, including SIGKILL.
/// The projected grant and persistent identity still govern recovery on restart.
pub struct WriterFence {
    dir: OwnedFd,
    exclusive: File,
}
impl Drop for WriterFence {
    fn drop(&mut self) {
        // A concurrently forking host process can briefly inherit an open file
        // description even with CLOEXEC. Release our flock at end of ownership.
        let _ = self.exclusive.unlock();
    }
}

fn file_at(dir: &OwnedFd, name: &str, flags: OFlag) -> Result<File, Errno> {
    let fd = openat(
        dir,
        name,
        flags | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )?;
    let stat = fstat(&fd)?;
    if SFlag::from_bits_truncate(stat.st_mode) != SFlag::S_IFREG
        || stat.st_uid != geteuid().as_raw()
        || stat.st_nlink != 1
        || stat.st_mode & 0o077 != 0
    {
        return Err(Errno::EPERM);
    }
    Ok(File::from(fd))
}
impl WriterFence {
    pub fn acquire(evidence: &Path) -> Result<Self, String> {
        let dir = open_directory(evidence)?;
        let exclusive = file_at(&dir, "checkout-writer.lock", OFlag::O_RDWR | OFlag::O_CREAT)
            .map_err(|_| "cannot open exclusive workspace writer fence")?;
        exclusive
            .try_lock()
            .map_err(|_| "workspace writer is still active")?;
        Ok(Self { dir, exclusive })
    }
    fn marker(&self) -> Result<Option<Marker>, String> {
        let mut bytes = Vec::new();
        let file = match file_at(&self.dir, ACTIVE, OFlag::O_RDONLY) {
            Ok(file) => file,
            Err(Errno::ENOENT) => return Ok(None),
            Err(_) => return Err("unsafe prior writer marker".into()),
        };
        file.take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read prior writer marker")?;
        if bytes.len() > 4096 {
            return Err("oversized prior writer marker".into());
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "invalid prior writer marker".into())
    }
    pub fn admit(&self, assignment: &Assignment, writer: &WriterIdentity) -> Result<(), String> {
        if self.marker()?.as_ref().is_some_and(|m| {
            m.assignment != *assignment
                || m.writer.generation >= writer.generation && m.writer != *writer
        }) {
            return Err("stale or foreign workspace writer generation".into());
        }
        Ok(())
    }

    pub fn admit_role(
        &self,
        assignment: &Assignment,
        _role: WriterRole,
        writer: &WriterIdentity,
    ) -> Result<(), String> {
        self.admit(assignment, writer)
    }
    /// Associate detached rebase metadata with the exact stopped predecessor,
    /// including when Git had already released its index lock before the OOM.
    pub fn recovery_source(
        &self,
        checkout: &Path,
        assignment: &Assignment,
        prior: Option<&WriterIdentity>,
    ) -> Result<Option<Uuid>, String> {
        let Some(old) = self.marker()? else {
            return Ok(None);
        };
        if old.assignment != *assignment || prior.is_some_and(|p| p != &old.writer) {
            return Ok(None);
        }
        let source = old.rebase_source.or_else(|| prior.map(|p| p.lease));
        if source.is_none() {
            return Ok(None);
        }
        let dir = open_directory(&checkout.join(".git"))?;
        let st = fstat(&dir).map_err(|_| "missing Git directory identity")?;
        Ok(source.filter(|_| old.device == device_id(st.st_dev) && old.inode == st.st_ino))
    }

    pub fn begin(
        &self,
        checkout: &Path,
        assignment: &Assignment,
        writer: &WriterIdentity,
        prior: Option<&WriterIdentity>,
        rebase_source: Option<Uuid>,
    ) -> Result<(), String> {
        let git = open_directory(&checkout.join(".git"))?;
        let directory = fstat(&git).map_err(|_| "missing Git directory identity")?;
        let marker = Marker {
            writer: writer.clone(),
            assignment: assignment.clone(),
            device: device_id(directory.st_dev),
            inode: directory.st_ino,
            rebase_source,
            role: None,
        };
        let old = self.marker()?;
        match fstatat(&git, "index.lock", AtFlags::AT_SYMLINK_NOFOLLOW) {
            Err(Errno::ENOENT) => {}
            Ok(s)
                if prior.is_some_and(|p| p.precedes(writer))
                    && old.as_ref().is_some_and(|m| {
                        prior == Some(&m.writer)
                            && m.device == marker.device
                            && m.inode == marker.inode
                    })
                    && s.st_nlink == 1
                    && s.st_uid == geteuid().as_raw()
                    && s.st_dev == directory.st_dev
                    && SFlag::from_bits_truncate(s.st_mode) == SFlag::S_IFREG =>
            {
                unlinkat(&git, "index.lock", UnlinkatFlags::NoRemoveDir)
                    .and_then(|_| fsync(&git))
                    .map_err(|_| "cannot remove confirmed orphan index lock")?;
            }
            _ => return Err("unproven Git index lock; preserving workspace".into()),
        }
        match unlinkat(&self.dir, NEXT, UnlinkatFlags::NoRemoveDir) {
            Ok(()) | Err(Errno::ENOENT) => {}
            Err(_) => return Err("invalid staged writer marker".into()),
        }
        let mut next = file_at(
            &self.dir,
            NEXT,
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL,
        )
        .map_err(|_| "cannot create writer marker")?;
        let bytes = serde_json::to_vec(&marker).map_err(|_| "invalid writer marker")?;
        next.write_all(&bytes)
            .and_then(|_| next.sync_all())
            .map_err(|_| "cannot persist writer marker")?;
        renameat(&self.dir, NEXT, &self.dir, ACTIVE)
            .and_then(|_| fsync(&self.dir))
            .map_err(|_| "cannot activate writer marker".into())
    }
}

#[cfg(test)]
#[path = "tests/writer_fence.rs"]
mod tests;
