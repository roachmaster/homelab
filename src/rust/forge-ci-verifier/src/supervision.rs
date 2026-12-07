//! Whole-run deadline and bounded preservation of abandoned same-action evidence.
use crate::filesystem::{read_owned, sync_dir, write_new};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::JoinHandle;
use std::time::Instant;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TemporaryRecord {
    version: u32,
    path: std::path::PathBuf,
    uid: u32,
}
pub(crate) fn record_temporary(
    active: &Path,
    path: &Path,
    uid: u32,
    owner: u32,
    group: u32,
) -> Result<(), String> {
    let body = TemporaryRecord {
        version: 1,
        path: path.into(),
        uid,
    };
    let raw = crate::filesystem::canonical(
        &serde_json::to_value(body).map_err(|_| "temporary_record_encode_failed")?,
    );
    write_new(&active.join("temporary.json"), &raw, owner, group, 0o600)?;
    sync_dir(active)
}
pub(crate) fn cleanup_recorded_temporary_in(
    active: &Path,
    uid: u32,
    owner: u32,
    tmp_root: &Path,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let record = active.join("temporary.json");
    if !record.symlink_metadata().is_ok() {
        return Ok(());
    }
    let value = forge_ci_common::strict_json::strict_parse(&read_owned(&record, owner, 4096)?)
        .map_err(|_| "invalid_temporary_record")?;
    let body: TemporaryRecord =
        serde_json::from_value(value).map_err(|_| "invalid_temporary_record")?;
    let name = body
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid_temporary_record")?;
    if body.version != 1
        || body.uid != uid
        || body.path.parent() != Some(tmp_root)
        || !name
            .strip_prefix("fci-")
            .is_some_and(|s| crate::admission::hex(s, 32))
    {
        return Err("invalid_temporary_record".into());
    }
    match fs::symlink_metadata(&body.path) {
        Ok(info) => {
            if !info.is_dir() || info.uid() != uid || info.mode() & 0o022 != 0 {
                return Err("unsafe_recorded_temporary".into());
            }
            crate::filesystem::no_symlink_components(&body.path)?;
            fs::remove_dir_all(&body.path).map_err(|_| "temporary_cleanup_failed")?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => return Err("temporary_cleanup_failed".into()),
    }
    Ok(())
}

pub(crate) struct DeadlineGuard {
    wake: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}
impl DeadlineGuard {
    pub fn start(
        deadline: Instant,
        cancelled: Arc<AtomicBool>,
        cancel_file: Option<PathBuf>,
    ) -> Result<Self, String> {
        let wake = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = wake.clone();
        let thread = std::thread::Builder::new()
            .name("forge-ci-deadline".into())
            .spawn(move || {
                let (mutex, condition) = &*signal;
                let Ok(mut complete) = mutex.lock() else {
                    cancelled.store(true, Ordering::SeqCst);
                    return;
                };
                loop {
                    if *complete {
                        return;
                    }
                    let now = Instant::now();
                    if now >= deadline || cancel_file.as_ref().is_some_and(|p| p.exists()) {
                        cancelled.store(true, Ordering::SeqCst);
                        return;
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    let wait = if cancel_file.is_some() {
                        remaining.min(std::time::Duration::from_millis(250))
                    } else {
                        remaining
                    };
                    match condition.wait_timeout(complete, wait) {
                        Ok((value, _)) => complete = value,
                        Err(_) => {
                            cancelled.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            })
            .map_err(|_| "deadline_supervisor_unavailable")?;
        Ok(Self {
            wake,
            thread: Some(thread),
        })
    }
}
impl Drop for DeadlineGuard {
    fn drop(&mut self) {
        let (mutex, condition) = &*self.wake;
        if let Ok(mut complete) = mutex.lock() {
            *complete = true;
            condition.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The immutable capture outlives a scratch slot or killed supervisor. A caller
/// cannot change its same-action source intent merely because no receipt exists.
pub(crate) fn capture_intent(
    results: &Path,
    action: &str,
    raw: &[u8],
    owner: u32,
    group: u32,
) -> Result<(), String> {
    let path = results.join(format!("{action}.captured-request.json"));
    if path.symlink_metadata().is_ok() {
        if read_owned(&path, owner, 65536)? != raw {
            return Err("replay_intent_changed".into());
        }
    } else {
        write_new(&path, raw, owner, group, 0o640)?;
        sync_dir(results)?;
    }
    Ok(())
}
pub(crate) fn preserve_abandoned(results: &Path, action: &str, owner: u32) -> Result<(), String> {
    let mut count = 0usize;
    let prefix = format!("{action}.abandoned-");
    for item in fs::read_dir(results).map_err(|_| "result_inventory_unavailable")? {
        let item = item.map_err(|_| "result_inventory_unavailable")?;
        if item
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with(&prefix))
        {
            count += 1;
            if count >= 64 {
                return Err("abandoned_attempt_limit".into());
            }
        }
    }
    let attempt = uuid::Uuid::new_v4();
    for (suffix, limit) in [
        ("log", 64 * 1024 * 1024),
        ("progress.jsonl", 4 * 1024 * 1024),
    ] {
        let path = results.join(format!("{action}.{suffix}"));
        if path.symlink_metadata().is_ok() {
            read_owned(&path, owner, limit)?;
            fs::rename(
                &path,
                results.join(format!("{action}.abandoned-{attempt}.{suffix}")),
            )
            .map_err(|_| "abandoned_evidence_preservation_failed")?;
            sync_dir(results)?;
        }
    }
    Ok(())
}
#[cfg(test)]
#[path = "supervision_test.rs"]
mod tests;
