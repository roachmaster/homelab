//! Lock the action, result store and dedicated build UID in one consistent order.
use crate::filesystem::directory;
use nix::fcntl::{Flock, FlockArg, OFlag};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
#[derive(Clone)]
pub(super) struct LockWait {
    pub(super) deadline: Instant,
    pub(super) cancellation: Arc<AtomicBool>,
    pub(super) cancel_file: Option<PathBuf>,
}
fn owned_lock(path: &Path, owner: u32, wait: &LockWait) -> Result<Flock<File>, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK).bits())
        .open(path)
        .map_err(|_| "executor_lock_unavailable")?;
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(|_| "executor_lock_unavailable")?;
    if !m.is_file() || m.uid() != owner || m.nlink() != 1 || m.mode() & 0o7777 != 0o600 {
        return Err("unsafe_executor_lock".into());
    }
    let mut file = file;
    loop {
        if Instant::now() >= wait.deadline
            || wait.cancellation.load(Ordering::SeqCst)
            || wait.cancel_file.as_ref().is_some_and(|p| p.exists())
        {
            return Err("executor_lock_cancelled_or_timed_out".into());
        }
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((returned, nix::errno::Errno::EWOULDBLOCK)) => {
                file = returned;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return Err("executor_lock_failed".into()),
        }
    }
}
pub(super) struct RunLocks {
    _action: Flock<File>,
    _scope: Flock<File>,
    _uid: Flock<File>,
}
pub(super) fn acquire_run_locks(
    global: &Path,
    results: &Path,
    action: &str,
    owner: u32,
    wait: &LockWait,
) -> Result<RunLocks, String> {
    let uid = owned_lock(global, owner, wait)?;
    let scope = owned_lock(&results.join("executor.lock"), owner, wait)?;
    let action = owned_lock(&results.join(format!("{action}.lock")), owner, wait)?;
    Ok(RunLocks {
        _action: action,
        _scope: scope,
        _uid: uid,
    })
}
pub(super) fn fixed_uid_lock() -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    directory(Path::new("/run"), 0)?;
    let root = Path::new("/run/forge-ci");
    match fs::DirBuilder::new().mode(0o700).create(root) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err("uid_lock_directory_unavailable".into()),
    }
    directory(root, 0)?;
    Ok(root.join("build-uid.lock"))
}

#[cfg(test)]
#[path = "host_test.rs"]
mod tests;
