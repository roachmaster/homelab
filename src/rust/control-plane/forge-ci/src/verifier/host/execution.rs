//! Execute and reap one fixed command through the pinned, privilege-dropping build helper.
use super::lifecycle::{strict, VerificationHost};
use crate::verifier::filesystem::{digest, read_owned, write_new};
use crate::verifier::host_env::HostEnv;
use crate::verifier::process::{ChildSpec, ChildState, ChildStatus};
use crate::verifier::source::trusted_environment;
use crate::verifier::{ExecutionRequest, ExecutionResult, ProcessAuthority};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};
impl<
        P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String>,
        E: HostEnv,
    > VerificationHost<P, E>
{
    pub(super) fn quiesce(&self, uid: u32) -> Result<(), String> {
        if uid == 0 {
            return Err("unsafe_build_uid".into());
        }
        let cancellation = Arc::new(AtomicBool::new(false));
        let mut kill = ExecutionRequest {
            argv: vec![
                "/usr/bin/pkill".into(),
                "-KILL".into(),
                "-u".into(),
                uid.to_string(),
            ],
            cwd: None,
            env: trusted_environment(),
            deadline: Instant::now() + Duration::from_secs(10),
            max_output: 65536,
            cancellation: cancellation.clone(),
            cancellation_file: None,
            log: None,
            authority: ProcessAuthority::TrustedObservation,
        };
        let result = self.process.execute(kill)?;
        if !matches!(result.code, 0 | 1) {
            return Err("build_termination_failed".into());
        }
        for _ in 0..30 {
            kill = ExecutionRequest {
                argv: vec!["/usr/bin/pgrep".into(), "-u".into(), uid.to_string()],
                cwd: None,
                env: trusted_environment(),
                deadline: Instant::now() + Duration::from_secs(5),
                max_output: 65536,
                cancellation: cancellation.clone(),
                cancellation_file: None,
                log: None,
                authority: ProcessAuthority::TrustedObservation,
            };
            let observed = self.process.execute(kill)?;
            if observed.code == 1 {
                return Ok(());
            }
            if observed.code != 0 {
                return Err("build_observation_failed".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("build_not_quiescent".into())
    }

    /// Capture failure diagnostics from this phase only. Reading ancillary output
    /// must never change the process outcome or make a failed stage eligible.
    pub(super) fn build_phase(
        &self,
        command: BuildCommand<'_>,
        kind: &str,
        log_path: &Path,
    ) -> Result<super::phases::PhaseExit, String> {
        let fs_root_uid = command.fs_root_uid;
        let offset = if kind == "tests" {
            command.log.metadata().ok().map(|m| m.len())
        } else {
            None
        };
        let result = self.build_output(command)?;
        let mut exit = super::phases::PhaseExit::from(result.code);
        if result.code != 0 && !result.interrupted {
            if let Some(start) = offset.and_then(|n| usize::try_from(n).ok()) {
                if let Ok(log) = read_owned(log_path, fs_root_uid, 64 * 1024 * 1024) {
                    exit.log = Some((log, start));
                }
            }
        }
        Ok(exit)
    }
    pub(super) fn build_command(&self, command: BuildCommand<'_>) -> Result<i32, String> {
        self.build_output(command).map(|r| r.code)
    }
    pub(super) fn build_output(
        &self,
        command: BuildCommand<'_>,
    ) -> Result<ExecutionResult, String> {
        let child_path = self.env.resolve_opt_path(&self.config.child_path()?)?;
        if digest(&read_owned(
            &child_path,
            command.fs_root_uid,
            128 * 1024 * 1024,
        )?) != self.config.child_sha256
        {
            return Err("child_digest_mismatch".into());
        }
        let path = command.active.join(format!("child-{}.json", command.index));
        let spec = ChildSpec {
            version: 2,
            supervisor_pid: std::process::id(),
            uid: command.uid,
            gid: command.gid,
            cwd: command.layout.source.clone(),
            argv: command.argv,
            env: command.layout.environment.clone(),
        };
        write_new(
            &path,
            &serde_json::to_vec(&spec).map_err(|_| "child_spec_encode_failed")?,
            command.fs_root_uid,
            command.fs_root_gid,
            0o400,
        )?;
        if Instant::now() >= command.deadline {
            return Ok(ExecutionResult {
                code: 124,
                stdout: Vec::new(),
                interrupted: true,
            });
        }
        let remaining = (63 * 1024 * 1024u64)
            .saturating_sub(command.log.metadata().map_err(|_| "log_unavailable")?.len())
            as usize;
        if remaining == 0 {
            return Err("process_output_limit".into());
        }
        let status_path = path.with_extension("status.json");
        write_new(
            &status_path,
            b"",
            command.fs_root_uid,
            command.fs_root_gid,
            0o600,
        )?;
        let response = self.process.execute(ExecutionRequest {
            argv: vec![
                child_path.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
            ],
            cwd: None,
            env: BTreeMap::new(),
            deadline: command.deadline,
            max_output: remaining,
            cancellation: command.cancellation,
            cancellation_file: Some(command.cancelled.to_path_buf()),
            log: Some(command.log.try_clone().map_err(|_| "log_clone_failed")?),
            authority: ProcessAuthority::PrivateBuildHelper {
                executable: child_path,
            },
        })?;
        self.quiesce(command.uid)?;
        let witness = read_owned(&status_path, command.fs_root_uid, 4096)
            .and_then(|raw| strict::<ChildStatus>(&raw));
        fs::remove_file(path).map_err(|_| "child_spec_cleanup_failed")?;
        fs::remove_file(status_path).map_err(|_| "child_status_cleanup_failed")?;
        let witness = match witness {
            Ok(witness) => witness,
            Err(_) => {
                return Err(if response.interrupted {
                    "cancelled"
                } else {
                    "private_child_setup_failed"
                }
                .into())
            }
        };
        if witness.version != 1
            || witness.supervisor_pid != std::process::id()
            || witness.uid != command.uid
            || witness.gid != command.gid
        {
            return Err("private_child_identity_mismatch".into());
        }
        if witness.state == ChildState::SetupFailed {
            return Err(closed_setup_reason(witness.reason.as_deref()).into());
        }
        if witness.state == ChildState::ExecFailed {
            return Err("private_child_exec_failed".into());
        }
        if response.code == 125 {
            return Err("private_child_setup_failed".into());
        }
        Ok(response)
    }
}
fn closed_setup_reason(reason: Option<&str>) -> &'static str {
    match reason {
        Some("session_isolation_failed") => "session_isolation_failed",
        Some("capability_proof_failed") => "capability_proof_failed",
        Some("group_proof_failed") => "group_proof_failed",
        Some("privilege_proof_failed") => "privilege_proof_failed",
        Some("network_isolation_failed") => "network_isolation_failed",
        Some("loopback_setup_failed") => "loopback_setup_failed",
        Some("supplementary_groups_failed") => "supplementary_groups_failed",
        Some("group_drop_failed") => "group_drop_failed",
        Some("uid_drop_failed") => "uid_drop_failed",
        Some("no_new_privileges_failed") => "no_new_privileges_failed",
        Some("capabilities_not_cleared") => "capabilities_not_cleared",
        Some("identity_drop_unproven") => "identity_drop_unproven",
        Some("parent_death_guard_failed") => "parent_death_guard_failed",
        Some("supervisor_disappeared") => "supervisor_disappeared",
        _ => "private_child_setup_failed",
    }
}
pub(super) struct BuildCommand<'a> {
    pub(super) argv: Vec<String>,
    pub(super) layout: &'a crate::verifier::source::SealedSource,
    pub(super) uid: u32,
    pub(super) gid: u32,
    pub(super) fs_root_uid: u32,
    pub(super) fs_root_gid: u32,
    pub(super) fs_build_uid: u32,
    pub(super) active: &'a Path,
    pub(super) index: usize,
    pub(super) deadline: Instant,
    pub(super) cancellation: Arc<AtomicBool>,
    pub(super) cancelled: &'a Path,
    pub(super) log: &'a File,
}

/// Record the measured duration of a child stage against the monotonic clock.
pub(crate) fn monotonic_ms() -> Result<i64, String> {
    let t = nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC)
        .map_err(|_| "clock_unavailable")?;
    Ok(t.tv_sec() * 1000 + t.tv_nsec() / 1_000_000)
}
/// Persist the control channel event before advancing the stage.
pub(super) fn progress(file: &mut File, value: &Value) -> Result<(), String> {
    let mut raw = serde_json::to_vec(value).map_err(|_| "progress_encode_failed")?;
    raw.push(b'\n');
    file.write_all(&raw)
        .and_then(|_| file.sync_all())
        .map_err(|_| "progress_write_failed".into())
}
