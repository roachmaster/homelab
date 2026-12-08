//! Unprivileged deterministic in-memory/temp-rooted host environment for tests.

use super::locks::{self, LockWait, RunLocks};
use super::{HostEnv, HostEnvRequest, HostEnvResponse, ResolvedAccounts};
use crate::verifier::filesystem::no_symlink_components;
use crate::verifier::stage::StageRequest;
use forge_core::io_client::IoClient;
use nix::unistd::geteuid;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Recorded `chown` operation performed during an offline verifier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedChown {
    pub path: PathBuf,
    pub uid: u32,
    pub gid: u32,
}

/// Recorded observational stage emission forwarded through [`HostEnv::emit_stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedStage {
    pub request_id: String,
}

/// Scriptable unprivileged [`HostEnv`] implementation backed by real temp-dir paths
/// and deterministic identity/clock/lock responses.
#[derive(Debug, Clone)]
pub struct MemoryHostEnv {
    pub opt_root: PathBuf,
    pub run_root: PathBuf,
    pub tmp_root: PathBuf,
    pub verifier_exe: PathBuf,
    pub root_caller: bool,
    pub accounts: ResolvedAccounts,
    pub expected_child_mode: u32,
    pub scripted_lock_error: Option<String>,
    pub scripted_chown_error: Option<String>,
    pub scripted_stage_error: Option<String>,
    pub chown_log: Arc<Mutex<Vec<RecordedChown>>>,
    pub stage_log: Arc<Mutex<Vec<RecordedStage>>>,
    clock_ms: Arc<Mutex<i64>>,
}

impl MemoryHostEnv {
    /// Create an unprivileged host environment anchored inside `sandbox_root`
    /// (which must be canonicalized on macOS so `/var` -> `/private/var` never triggers
    /// symlink-traversal guards).
    pub fn new(sandbox_root: &Path) -> Self {
        let fs_uid = geteuid().as_raw();
        let fs_gid = nix::unistd::getegid().as_raw();
        let opt_root = sandbox_root.join("opt-forge-ci");
        let run_root = sandbox_root.join("run");
        let tmp_root = sandbox_root.join("tmp");
        Self {
            verifier_exe: opt_root.join("forge-native-ci-verifier"),
            opt_root,
            run_root,
            tmp_root,
            root_caller: true,
            accounts: ResolvedAccounts {
                build_uid: 1001,
                build_gid: 1001,
                build_group_name: "forge_ci".into(),
                submitter_uid: 1002,
                submitter_gid: 1002,
                fs_root_uid: fs_uid,
                fs_root_gid: fs_gid,
                fs_build_uid: fs_uid,
                fs_build_gid: fs_gid,
                fs_submitter_uid: fs_uid,
                fs_submitter_gid: fs_gid,
            },
            expected_child_mode: 0o700,
            scripted_lock_error: None,
            scripted_chown_error: None,
            scripted_stage_error: None,
            chown_log: Arc::new(Mutex::new(Vec::new())),
            stage_log: Arc::new(Mutex::new(Vec::new())),
            clock_ms: Arc::new(Mutex::new(10_000)),
        }
    }
}

impl IoClient for MemoryHostEnv {
    type Request = HostEnvRequest;
    type Response = HostEnvResponse;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        use std::os::unix::fs::MetadataExt;
        match request {
            HostEnvRequest::EnsureRootCaller => {
                if !self.root_caller {
                    return Err("privileged_action_denied".into());
                }
                Ok(HostEnvResponse::Ack)
            }
            HostEnvRequest::ResolveAccounts {
                build_user: _,
                submitter_user: _,
            } => Ok(HostEnvResponse::Accounts(self.accounts.clone())),
            HostEnvRequest::CurrentExe => Ok(HostEnvResponse::Path(self.verifier_exe.clone())),
            HostEnvRequest::ResolveOptPath(path) => {
                if let Ok(rel) = path.strip_prefix("/opt/forge-ci") {
                    Ok(HostEnvResponse::Path(self.opt_root.join(rel)))
                } else {
                    Ok(HostEnvResponse::Path(path))
                }
            }
            HostEnvRequest::FixedUidLockPath => {
                locks::fixed_uid_lock(&self.run_root, self.accounts.fs_root_uid)
                    .map(HostEnvResponse::Path)
            }
            HostEnvRequest::VerifyChildMetadata(child_path) => {
                no_symlink_components(&child_path)?;
                let child =
                    std::fs::symlink_metadata(&child_path).map_err(|_| "child_unavailable")?;
                if child.uid() != self.accounts.fs_root_uid
                    || child.mode() & 0o7777 != self.expected_child_mode
                {
                    return Err("private_child_mode_invalid".into());
                }
                Ok(HostEnvResponse::Ack)
            }
            HostEnvRequest::Chown {
                path,
                uid,
                gid,
                context_err,
            } => {
                if let Some(err) = &self.scripted_chown_error {
                    return Err(if err.is_empty() {
                        context_err.to_string()
                    } else {
                        err.clone()
                    });
                }
                self.chown_log
                    .lock()
                    .map_err(|_| context_err.to_string())?
                    .push(RecordedChown { path, uid, gid });
                Ok(HostEnvResponse::Ack)
            }
            HostEnvRequest::MonotonicMs => {
                let mut ms = self
                    .clock_ms
                    .lock()
                    .map_err(|_| "monotonic_clock_unavailable".to_string())?;
                *ms += 25;
                Ok(HostEnvResponse::Milliseconds(*ms))
            }
        }
    }
}

impl HostEnv for MemoryHostEnv {
    fn opt_base_dir(&self) -> &Path {
        &self.opt_root
    }

    fn tmp_root(&self) -> &Path {
        &self.tmp_root
    }

    fn fs_root_uid(&self) -> u32 {
        self.accounts.fs_root_uid
    }

    fn verify_installed_tool(&self, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        no_symlink_components(path)?;
        for ancestor in path.ancestors().skip(1) {
            if ancestor.starts_with(&self.opt_root)
                || ancestor
                    .parent()
                    .is_some_and(|p| p == self.opt_root.parent().unwrap_or(Path::new("/")))
            {
                crate::verifier::filesystem::directory(ancestor, self.accounts.fs_root_uid)?;
            }
        }
        let m = std::fs::symlink_metadata(path).map_err(|_| "coverage_tool_unavailable")?;
        if !m.is_file()
            || m.uid() != self.accounts.fs_root_uid
            || m.mode() & 0o022 != 0
            || m.mode() & 0o111 == 0
        {
            return Err("untrusted_coverage_tool".into());
        }
        Ok(())
    }

    fn acquire_run_locks(
        &self,
        global: &Path,
        results: &Path,
        action: &str,
        owner: u32,
        wait: &LockWait,
    ) -> Result<RunLocks, String> {
        if let Some(err) = &self.scripted_lock_error {
            return Err(err.clone());
        }
        locks::acquire_run_locks(global, results, action, owner, wait)
    }

    fn emit_stage(&self, request: StageRequest) -> Result<(), String> {
        if let Some(err) = &self.scripted_stage_error {
            return Err(err.clone());
        }
        self.stage_log
            .lock()
            .map_err(|_| "stage_log_poisoned".to_string())?
            .push(RecordedStage {
                request_id: request.request_id,
            });
        Ok(())
    }
}
