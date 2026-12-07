//! Production [`NativeHostEnv`] for the real POSIX OS, accounts, and stage emission.

use super::locks::{self, LockWait, RunLocks};
use crate::verifier::filesystem::no_symlink_components;
use crate::verifier::stage::StageRequest;
use forge_core::io_client::IoClient;
use nix::unistd::{chown as posix_chown, geteuid, getuid, Gid, Group, Uid, User};
use std::path::{Path, PathBuf};

/// Logical + filesystem ownership identities resolved for one verifier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAccounts {
    /// Logical UID passed to the unprivileged child spawner (`ChildSpec`).
    pub build_uid: u32,
    /// Logical GID passed to the unprivileged child spawner (`ChildSpec`).
    pub build_gid: u32,
    /// Primary group name of `build_user` (`forge_ci` expected).
    pub build_group_name: String,
    /// Logical UID of the Jenkins/CI submitter account.
    pub submitter_uid: u32,
    /// Logical GID of the Jenkins/CI submitter account.
    pub submitter_gid: u32,
    /// Filesystem owner UID checked for root-owned paths (`0` natively, `euid` in memory).
    pub fs_root_uid: u32,
    /// Filesystem group GID used for root-owned files (`0` natively, `egid` in memory).
    pub fs_root_gid: u32,
    /// Filesystem owner UID checked for build-owned workspace paths.
    pub fs_build_uid: u32,
    /// Filesystem group GID checked for build-owned workspace paths.
    pub fs_build_gid: u32,
    /// Filesystem owner UID checked for submitter-owned spool paths.
    pub fs_submitter_uid: u32,
    /// Filesystem group GID checked for submitter-owned spool & receipt reader files.
    pub fs_submitter_gid: u32,
}

/// Typed host-environment I/O requests routed through [`HostEnv`] (`IoClient`).
#[derive(Debug, Clone)]
pub enum HostEnvRequest {
    EnsureRootCaller,
    ResolveAccounts {
        build_user: String,
        submitter_user: String,
    },
    CurrentExe,
    ResolveOptPath(PathBuf),
    FixedUidLockPath,
    VerifyChildMetadata(PathBuf),
    Chown {
        path: PathBuf,
        uid: u32,
        gid: u32,
        context_err: &'static str,
    },
    MonotonicMs,
}

/// Typed responses returned by [`HostEnv::execute`].
#[derive(Debug, Clone)]
pub enum HostEnvResponse {
    Ack,
    Accounts(ResolvedAccounts),
    Path(PathBuf),
    Milliseconds(i64),
}

/// Host OS abstraction plugged into [`crate::verifier::VerificationHost`].
pub trait HostEnv:
    IoClient<Request = HostEnvRequest, Response = HostEnvResponse, Error = String> + Send + Sync
{
    fn opt_base_dir(&self) -> &Path;
    fn tmp_root(&self) -> &Path;
    fn fs_root_uid(&self) -> u32;

    fn ensure_root_caller(&self) -> Result<(), String> {
        match self.execute(HostEnvRequest::EnsureRootCaller)? {
            HostEnvResponse::Ack => Ok(()),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn resolve_accounts(
        &self,
        build_user: &str,
        submitter_user: &str,
    ) -> Result<ResolvedAccounts, String> {
        match self.execute(HostEnvRequest::ResolveAccounts {
            build_user: build_user.into(),
            submitter_user: submitter_user.into(),
        })? {
            HostEnvResponse::Accounts(accounts) => Ok(accounts),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn current_exe(&self) -> Result<PathBuf, String> {
        match self.execute(HostEnvRequest::CurrentExe)? {
            HostEnvResponse::Path(path) => Ok(path),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn resolve_opt_path(&self, path: &Path) -> Result<PathBuf, String> {
        match self.execute(HostEnvRequest::ResolveOptPath(path.to_path_buf()))? {
            HostEnvResponse::Path(resolved) => Ok(resolved),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn fixed_uid_lock_path(&self) -> Result<PathBuf, String> {
        match self.execute(HostEnvRequest::FixedUidLockPath)? {
            HostEnvResponse::Path(path) => Ok(path),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn verify_child_metadata(&self, child_path: &Path) -> Result<(), String> {
        match self.execute(HostEnvRequest::VerifyChildMetadata(
            child_path.to_path_buf(),
        ))? {
            HostEnvResponse::Ack => Ok(()),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn chown(
        &self,
        path: &Path,
        uid: u32,
        gid: u32,
        context_err: &'static str,
    ) -> Result<(), String> {
        match self.execute(HostEnvRequest::Chown {
            path: path.to_path_buf(),
            uid,
            gid,
            context_err,
        })? {
            HostEnvResponse::Ack => Ok(()),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn monotonic_ms(&self) -> Result<i64, String> {
        match self.execute(HostEnvRequest::MonotonicMs)? {
            HostEnvResponse::Milliseconds(ms) => Ok(ms),
            _ => Err("unexpected_host_env_response".into()),
        }
    }

    fn verify_installed_tool(&self, path: &Path) -> Result<(), String>;

    fn acquire_run_locks(
        &self,
        global: &Path,
        results: &Path,
        action: &str,
        owner: u32,
        wait: &LockWait,
    ) -> Result<RunLocks, String>;

    fn emit_stage(&self, request: StageRequest) -> Result<(), String>;
}

/// Production host environment talking to the real POSIX OS, `/opt/forge-ci`,
/// `/run/forge-ci`, `/tmp`, and `StageTransport`.
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeHostEnv;

impl IoClient for NativeHostEnv {
    type Request = HostEnvRequest;
    type Response = HostEnvResponse;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        use std::os::unix::fs::MetadataExt;
        match request {
            HostEnvRequest::EnsureRootCaller => {
                if getuid().as_raw() != 0 || geteuid().as_raw() != 0 {
                    return Err("privileged_action_denied".into());
                }
                Ok(HostEnvResponse::Ack)
            }
            HostEnvRequest::ResolveAccounts {
                build_user,
                submitter_user,
            } => {
                let account = User::from_name(&build_user)
                    .map_err(|_| "build_account_unavailable")?
                    .ok_or("build_account_unavailable")?;
                let submitter = User::from_name(&submitter_user)
                    .map_err(|_| "submitter_account_unavailable")?
                    .ok_or("submitter_account_unavailable")?;
                let group = Group::from_gid(account.gid)
                    .map_err(|_| "build_group_unavailable")?
                    .ok_or("build_group_unavailable")?;
                Ok(HostEnvResponse::Accounts(ResolvedAccounts {
                    build_uid: account.uid.as_raw(),
                    build_gid: account.gid.as_raw(),
                    build_group_name: group.name,
                    submitter_uid: submitter.uid.as_raw(),
                    submitter_gid: submitter.gid.as_raw(),
                    fs_root_uid: 0,
                    fs_root_gid: 0,
                    fs_build_uid: account.uid.as_raw(),
                    fs_build_gid: account.gid.as_raw(),
                    fs_submitter_uid: submitter.uid.as_raw(),
                    fs_submitter_gid: submitter.gid.as_raw(),
                }))
            }
            HostEnvRequest::CurrentExe => std::env::current_exe()
                .map(HostEnvResponse::Path)
                .map_err(|_| "verifier_identity_unavailable".into()),
            HostEnvRequest::ResolveOptPath(path) => Ok(HostEnvResponse::Path(path)),
            HostEnvRequest::FixedUidLockPath => {
                locks::fixed_uid_lock(Path::new("/run"), 0).map(HostEnvResponse::Path)
            }
            HostEnvRequest::VerifyChildMetadata(child_path) => {
                no_symlink_components(&child_path)?;
                let child =
                    std::fs::symlink_metadata(&child_path).map_err(|_| "child_unavailable")?;
                if child.uid() != 0 || child.gid() != 0 || child.mode() & 0o7777 != 0o700 {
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
                posix_chown(&path, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid)))
                    .map_err(|_| context_err.to_string())?;
                Ok(HostEnvResponse::Ack)
            }
            HostEnvRequest::MonotonicMs => {
                crate::verifier::host::execution::monotonic_ms().map(HostEnvResponse::Milliseconds)
            }
        }
    }
}

impl HostEnv for NativeHostEnv {
    fn opt_base_dir(&self) -> &Path {
        Path::new("/opt/forge-ci")
    }

    fn tmp_root(&self) -> &Path {
        Path::new("/tmp")
    }

    fn fs_root_uid(&self) -> u32 {
        0
    }

    fn verify_installed_tool(&self, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        no_symlink_components(path)?;
        for ancestor in path.ancestors().skip(1) {
            crate::verifier::filesystem::directory(ancestor, 0)?;
        }
        let m = std::fs::symlink_metadata(path).map_err(|_| "coverage_tool_unavailable")?;
        if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 || m.mode() & 0o111 == 0 {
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
        locks::acquire_run_locks(global, results, action, owner, wait)
    }

    fn emit_stage(&self, request: StageRequest) -> Result<(), String> {
        crate::verifier::stage::StageTransport.execute(request)
    }
}
