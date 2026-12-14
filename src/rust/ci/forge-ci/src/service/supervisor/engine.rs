//! Single-slot FIFO subprocess supervisor built over `forge-clients/process-streaming`
//! (`ProcessSessionOps`, `ProcessHandle`) and `forge-clients::fs` (`FsOps`).

use crate::service::config::{ServiceConfig, ServiceMode};
use crate::service::ledger::{
    DurableLedger, EnqueueRequest, LedgerError, RunCompletion, RunRecord, RunStatus, Verdict,
};
use crate::verifier::{
    ActionRequest as NativeRequest, Stage1EvidenceDelivery, Stage1EvidenceRecorder,
};
use forge_ci_common::stage1_evidence::{
    ActionRequest as Stage1Stamp, Stage1EvidenceRule, Stage1Report, Stage1Verdict,
    STAGE1_STAMP_FIELD,
};
use forge_ci_common::strict_json::strict_parse;
use forge_clients::boot::FacadeProvider;
use forge_clients::fs::{FsError, FsOps};
use forge_clients::process::{
    EnvPolicy, ExitStatus, ProcessHandle, ProcessSessionOps, StreamEvent, StreamSpawnRequest,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Health and ledger summary exported for loopback monitoring.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EngineStats {
    pub active_run: Option<u64>,
    pub queue_depth: usize,
    pub next_run_number: u64,
}

#[derive(Default)]
struct WakeState {
    stop: bool,
    wakeup_seq: u64,
    cancelled_runs: HashSet<u64>,
}

/// Supervised single-slot execution engine backed by [`DurableLedger`] and [`FacadeProvider`].
pub struct SupervisorEngine {
    config: ServiceConfig,
    stage1_evidence: Option<Stage1EvidenceRecorder>,
    facade: FacadeProvider,
    ledger: Arc<Mutex<DurableLedger>>,
    wake: Arc<(Mutex<WakeState>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for SupervisorEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupervisorEngine")
            .field("bind_addr", &self.config.bind_addr)
            .field("state_dir", &self.config.state_dir)
            .finish_non_exhaustive()
    }
}

/// Return current Unix epoch timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SupervisorEngine {
    /// Load durable state from `config.state_dir` and start the single-slot FIFO worker thread.
    pub fn start(config: ServiceConfig, facade: FacadeProvider) -> Result<Arc<Self>, LedgerError> {
        Self::start_with_stage1_evidence(config, facade, None)
    }

    pub(crate) fn start_with_stage1_evidence(
        config: ServiceConfig,
        facade: FacadeProvider,
        stage1_evidence: Option<Stage1EvidenceRecorder>,
    ) -> Result<Arc<Self>, LedgerError> {
        config
            .validate()
            .map_err(|err| LedgerError::InvalidRequest(err.to_string()))?;
        let ledger = match config.mode {
            ServiceMode::Verification => {
                let fs = facade
                    .fs()
                    .map_err(|err| LedgerError::Storage(err.to_string()))?;
                let _ = facade
                    .process_session()
                    .map_err(|err| LedgerError::Storage(err.to_string()))?;
                let ledger = DurableLedger::load_or_init(fs, &config.state_dir)?;
                maintain_run_logs(fs, &config);
                ledger
            }
            ServiceMode::Planning => DurableLedger::empty(&config.state_dir),
        };

        let engine = Arc::new(Self {
            config,
            stage1_evidence,
            facade,
            ledger: Arc::new(Mutex::new(ledger)),
            wake: Arc::new((Mutex::new(WakeState::default()), Condvar::new())),
            worker: Mutex::new(None),
        });

        if engine.config.mode == ServiceMode::Planning {
            return Ok(engine);
        }
        let weak = Arc::downgrade(&engine);
        let handle = thread::Builder::new()
            .name("forge-ci-service-slot".to_string())
            .spawn(move || {
                if let Some(strong) = weak.upgrade() {
                    strong.worker_loop();
                }
            })
            .map_err(|err| LedgerError::Storage(format!("spawn worker thread: {err}")))?;

        *engine.worker.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        Ok(engine)
    }

    pub fn config(&self) -> &ServiceConfig {
        &self.config
    }

    pub fn facade(&self) -> &FacadeProvider {
        &self.facade
    }

    /// Enqueue a verification action onto the durable FIFO queue and wake the single-slot worker.
    pub fn submit(
        &self,
        action_id: String,
        branch_scope: String,
        verification_profile: String,
        supplied_manifest_sha256: Option<String>,
    ) -> Result<(RunRecord, bool), LedgerError> {
        self.require_verification()?;
        let fs = self.fs()?;
        let mut ledger = self.ledger.lock().unwrap_or_else(|p| p.into_inner());
        let outcome = ledger.enqueue_for_policy(
            fs,
            EnqueueRequest {
                action_id,
                branch_scope,
                verification_profile,
                supplied_manifest_sha256,
                now_ms: now_ms(),
            },
            &self.config.policy_sha256,
        )?;
        drop(ledger);
        if outcome.1 {
            self.notify_worker();
        }
        Ok(outcome)
    }

    /// Cancel a queued run immediately or signal the active run in the single execution slot.
    pub fn cancel(&self, run_number: u64) -> Result<(RunRecord, bool), LedgerError> {
        self.require_verification()?;
        let fs = self.fs()?;
        let mut ledger = self.ledger.lock().unwrap_or_else(|p| p.into_inner());
        let (record, immediate) = ledger.try_cancel_queued(fs, run_number, now_ms())?;
        drop(ledger);
        if !immediate && record.status == RunStatus::Running {
            let (lock, cvar) = &*self.wake;
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            st.cancelled_runs.insert(run_number);
            st.wakeup_seq += 1;
            cvar.notify_all();
            return Ok((record, true));
        }
        Ok((record, immediate))
    }

    pub fn get_by_run(&self, run_number: u64) -> Option<RunRecord> {
        self.ledger
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_by_run(run_number)
    }

    pub fn get_by_action(&self, action_id: &str) -> Option<RunRecord> {
        self.ledger
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_by_action(action_id)
    }

    pub fn history(
        &self,
        limit: Option<usize>,
        branch_scope: Option<&str>,
        status: Option<RunStatus>,
    ) -> Vec<RunRecord> {
        let bounded = limit
            .unwrap_or(self.config.max_history_entries)
            .clamp(1, self.config.max_history_entries);
        self.ledger
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .history(bounded, branch_scope, status)
    }

    pub fn read_output(&self, run_number: u64) -> Result<String, LedgerError> {
        let record = self
            .get_by_run(run_number)
            .ok_or_else(|| LedgerError::NotFound(format!("run {run_number} not found")))?;
        let Some(rel_path) = record.log_file else {
            return Ok(String::new());
        };
        let fs = self.fs()?;
        let full = self.config.state_dir.join(rel_path);
        match fs.read_bytes(full) {
            Ok(raw) => Ok(String::from_utf8_lossy(&raw).into_owned()),
            Err(FsError::NotFound(_)) => Ok(String::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn stats(&self) -> EngineStats {
        let ledger = self.ledger.lock().unwrap_or_else(|p| p.into_inner());
        EngineStats {
            active_run: ledger.active_run(),
            queue_depth: ledger.queue_len(),
            next_run_number: ledger.next_run_number(),
        }
    }

    pub fn is_stopping(&self) -> bool {
        let (lock, _) = &*self.wake;
        lock.lock().unwrap_or_else(|p| p.into_inner()).stop
    }

    /// Signal stop, terminate any active child cleanly, and join the single-slot worker.
    pub fn stop(&self) {
        {
            let (lock, cvar) = &*self.wake;
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            st.stop = true;
            st.wakeup_seq += 1;
            cvar.notify_all();
        }
        let handle = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(join) = handle {
            let _ = join.join();
        }
    }

    fn fs(&self) -> Result<&dyn FsOps, LedgerError> {
        self.facade
            .fs()
            .map_err(|err| LedgerError::Storage(err.to_string()))
    }

    fn require_verification(&self) -> Result<(), LedgerError> {
        match self.config.mode {
            ServiceMode::Verification => Ok(()),
            ServiceMode::Planning => Err(LedgerError::Conflict(
                "verification is disabled in planning mode".into(),
            )),
        }
    }

    fn session(&self) -> Result<&dyn ProcessSessionOps, LedgerError> {
        self.facade
            .process_session()
            .map_err(|err| LedgerError::Storage(err.to_string()))
    }

    fn notify_worker(&self) {
        let (lock, cvar) = &*self.wake;
        let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
        st.wakeup_seq += 1;
        cvar.notify_all();
    }

    fn is_run_cancelled(&self, run_number: u64) -> bool {
        let (lock, _) = &*self.wake;
        lock.lock()
            .unwrap_or_else(|p| p.into_inner())
            .cancelled_runs
            .contains(&run_number)
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let next_run = {
                if self.is_stopping() {
                    break;
                }
                let Ok(fs) = self.fs() else {
                    break;
                };
                let mut ledger = self.ledger.lock().unwrap_or_else(|p| p.into_inner());
                ledger.dequeue_next(fs, now_ms()).ok().flatten()
            };

            match next_run {
                Some(record) => {
                    self.execute_one(&record);
                }
                None => {
                    let (lock, cvar) = &*self.wake;
                    let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
                    if st.stop {
                        break;
                    }
                    let seen = st.wakeup_seq;
                    while !st.stop && st.wakeup_seq == seen {
                        st = cvar.wait(st).unwrap_or_else(|p| p.into_inner());
                    }
                    if st.stop {
                        break;
                    }
                }
            }
        }
    }

    fn execute_one(&self, record: &RunRecord) {
        let completion = self.run_subprocess(record);
        if let Ok(fs) = self.fs() {
            {
                let mut ledger = self.ledger.lock().unwrap_or_else(|p| p.into_inner());
                let _ = ledger.mark_finished(fs, record.run_number, completion);
            }
            maintain_run_logs(fs, &self.config);
        }
    }

    fn run_subprocess(&self, record: &RunRecord) -> RunCompletion {
        let session = match self.session() {
            Ok(session) => session,
            Err(err) => {
                return failed_without_spawn(format!("process session unavailable: {err}"), true);
            }
        };
        let fs = match self.fs() {
            Ok(fs) => fs,
            Err(err) => {
                return failed_without_spawn(format!("filesystem facade unavailable: {err}"), true);
            }
        };

        let mut argv = self.config.check_command.clone();
        argv.push(record.action_id.clone());

        let run_num = record.run_number.to_string();
        let env = BTreeMap::from([
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("FORGE_ACTION_ID".to_string(), record.action_id.clone()),
            ("BUILD_NUMBER".to_string(), run_num.clone()),
            ("FORGE_RUN_NUMBER".to_string(), run_num),
            ("JOB_NAME".to_string(), "forge-native-candidate".to_string()),
            (
                "FORGE_WORKFLOW_PROFILE".to_string(),
                record.verification_profile.clone(),
            ),
            (
                "FORGE_GATE_MANIFEST".to_string(),
                record.gate_profile_ref.clone(),
            ),
            (
                "FORGE_GATE_MANIFEST_SHA256".to_string(),
                record.gate_manifest_sha256.clone(),
            ),
        ]);

        let mut handle = match session.spawn(StreamSpawnRequest {
            argv,
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: env,
            },
            piped_stdin: false,
            credentials: None,
        }) {
            Ok(handle) => handle,
            Err(err) => {
                return failed_without_spawn(format!("verifier spawn failed: {err}"), true);
            }
        };

        let grace = Duration::from_secs(self.config.shutdown_grace_seconds);
        let deadline = Instant::now() + Duration::from_secs(self.config.timeout_seconds);
        let mut hasher = Sha256::new();
        let mut captured = Vec::new();
        let mut total_bytes = 0usize;
        let mut truncated = false;
        let mut open_streams = 2usize;
        let mut interrupt: Option<(RunStatus, &'static str, bool)> = None;

        while open_streams > 0 {
            if self.is_stopping() {
                let reaped = handle.terminate_and_reap(grace, grace).unwrap_or(false);
                drain_remaining(
                    &mut *handle,
                    &mut hasher,
                    &mut captured,
                    &mut total_bytes,
                    &mut truncated,
                    self.config.max_output_bytes,
                );
                interrupt = Some((RunStatus::Interrupted, "interrupted_by_shutdown", reaped));
                break;
            }
            if self.is_run_cancelled(record.run_number) {
                let reaped = handle.terminate_and_reap(grace, grace).unwrap_or(false);
                drain_remaining(
                    &mut *handle,
                    &mut hasher,
                    &mut captured,
                    &mut total_bytes,
                    &mut truncated,
                    self.config.max_output_bytes,
                );
                interrupt = Some((RunStatus::Cancelled, "cancelled_while_running", reaped));
                break;
            }
            if Instant::now() >= deadline {
                let reaped = handle.terminate_and_reap(grace, grace).unwrap_or(false);
                drain_remaining(
                    &mut *handle,
                    &mut hasher,
                    &mut captured,
                    &mut total_bytes,
                    &mut truncated,
                    self.config.max_output_bytes,
                );
                interrupt = Some((RunStatus::TimedOut, "verifier_timeout", reaped));
                break;
            }

            match handle.recv_timeout(Duration::from_millis(50)) {
                Some((_, StreamEvent::Chunk(bytes))) => {
                    record_chunk(
                        &bytes,
                        &mut hasher,
                        &mut captured,
                        &mut total_bytes,
                        &mut truncated,
                        self.config.max_output_bytes,
                    );
                    while let Some((_, extra)) = handle.try_recv() {
                        match extra {
                            StreamEvent::Chunk(more) => record_chunk(
                                &more,
                                &mut hasher,
                                &mut captured,
                                &mut total_bytes,
                                &mut truncated,
                                self.config.max_output_bytes,
                            ),
                            StreamEvent::Eof => open_streams = open_streams.saturating_sub(1),
                        }
                    }
                }
                Some((_, StreamEvent::Eof)) => {
                    open_streams = open_streams.saturating_sub(1);
                }
                None => {
                    if handle.try_wait().ok().flatten().is_some() {
                        // Drain any remaining scripted/buffered events, then exit.
                        if handle.try_recv().is_none() {
                            break;
                        }
                    }
                }
            }
        }

        let (exit_code, process_cleanup) = match interrupt {
            Some((_, _, reaped)) => (read_exit_code(&mut *handle), reaped),
            None => wait_for_exit_or_reap(&mut *handle, grace),
        };

        let rel_log = format!("runs/run-{}.log", record.run_number);
        let log_file = if fs
            .write_bytes(self.config.state_dir.join(&rel_log), captured)
            .is_ok()
        {
            Some(rel_log)
        } else {
            None
        };
        let output_sha256 = Some(format!("{:x}", hasher.finalize()));

        if let Some((status, reason, reaped)) = interrupt {
            return RunCompletion {
                status,
                verdict: Verdict::Failed,
                cleanup_confirmed: reaped,
                exit_code,
                failure_reason: Some(reason.to_string()),
                output_sha256,
                output_bytes: total_bytes,
                output_truncated: truncated,
                log_file,
                finished_at_ms: now_ms(),
            };
        }

        let mut cleanup_confirmed = process_cleanup;
        let mut status = if exit_code == Some(0) && cleanup_confirmed {
            RunStatus::Passed
        } else {
            RunStatus::Failed
        };
        let mut verdict = if status == RunStatus::Passed {
            Verdict::Passed
        } else {
            Verdict::Failed
        };
        let mut failure_reason = match exit_code {
            Some(0) if cleanup_confirmed => None,
            Some(0) => Some("process_cleanup_unconfirmed".to_string()),
            Some(code) => Some(format!("verifier_exited_{code}")),
            None => Some("verifier_exit_unknown".to_string()),
        };

        if status == RunStatus::Passed {
            if let Some(reason) =
                verify_result_receipt(fs, &self.config, record, self.stage1_evidence.as_ref())
            {
                status = RunStatus::Failed;
                verdict = Verdict::Failed;
                cleanup_confirmed = false;
                failure_reason = Some(reason);
            }
        }

        RunCompletion {
            status,
            verdict,
            cleanup_confirmed,
            exit_code,
            failure_reason,
            output_sha256,
            output_bytes: total_bytes,
            output_truncated: truncated,
            log_file,
            finished_at_ms: now_ms(),
        }
    }
}

impl Drop for SupervisorEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn maintain_run_logs(fs: &dyn FsOps, config: &ServiceConfig) {
    if let Err(error) = super::log_retention::prune_run_logs(fs, config) {
        eprintln!("forge-ci-service: could not enforce run log retention: {error}");
    }
}

fn failed_without_spawn(reason: String, cleanup_confirmed: bool) -> RunCompletion {
    RunCompletion {
        status: RunStatus::Failed,
        verdict: Verdict::Failed,
        cleanup_confirmed,
        exit_code: None,
        failure_reason: Some(reason),
        output_sha256: None,
        output_bytes: 0,
        output_truncated: false,
        log_file: None,
        finished_at_ms: now_ms(),
    }
}

fn record_chunk(
    bytes: &[u8],
    hasher: &mut Sha256,
    captured: &mut Vec<u8>,
    total_bytes: &mut usize,
    truncated: &mut bool,
    max_output_bytes: usize,
) {
    hasher.update(bytes);
    *total_bytes = total_bytes.saturating_add(bytes.len());
    if captured.len() < max_output_bytes {
        let remaining = max_output_bytes - captured.len();
        let take = remaining.min(bytes.len());
        captured.extend_from_slice(&bytes[..take]);
        if take < bytes.len() {
            *truncated = true;
        }
    } else if !bytes.is_empty() {
        *truncated = true;
    }
}

fn drain_remaining(
    handle: &mut dyn ProcessHandle,
    hasher: &mut Sha256,
    captured: &mut Vec<u8>,
    total_bytes: &mut usize,
    truncated: &mut bool,
    max_output_bytes: usize,
) {
    while let Some((_, ev)) = handle.try_recv() {
        if let StreamEvent::Chunk(bytes) = ev {
            record_chunk(
                bytes.as_slice(),
                hasher,
                captured,
                total_bytes,
                truncated,
                max_output_bytes,
            );
        }
    }
}

fn map_exit(status: ExitStatus) -> i32 {
    match status {
        ExitStatus::Exited(code) => code,
        ExitStatus::Signaled(sig) => -sig,
    }
}

fn read_exit_code(handle: &mut dyn ProcessHandle) -> Option<i32> {
    handle.try_wait().ok().flatten().map(map_exit)
}

fn wait_for_exit_or_reap(handle: &mut dyn ProcessHandle, grace: Duration) -> (Option<i32>, bool) {
    let deadline = Instant::now() + grace;
    loop {
        match handle.try_wait() {
            Ok(Some(status)) => return (Some(map_exit(status)), true),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let reaped = handle.terminate_and_reap(grace, grace).unwrap_or(false);
                    return (read_exit_code(handle), reaped);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let reaped = handle.terminate_and_reap(grace, grace).unwrap_or(false);
                return (None, reaped);
            }
        }
    }
}

fn verify_result_receipt(
    fs: &dyn FsOps,
    config: &ServiceConfig,
    record: &RunRecord,
    recorder: Option<&Stage1EvidenceRecorder>,
) -> Option<String> {
    let receipt_path = config
        .results_root
        .join(format!("{}.json", record.action_id));
    match fs.exists(receipt_path.clone()) {
        Ok(true) => {}
        Ok(false) => return Some("receipt_missing".to_string()),
        Err(err) => return Some(format!("receipt_stat_failed: {err}")),
    }
    let raw = match fs.read_bytes(receipt_path) {
        Ok(bytes) => bytes,
        Err(err) => return Some(format!("receipt_read_failed: {err}")),
    };
    let parsed = match strict_parse(&raw) {
        Ok(value) => value,
        Err(err) => return Some(format!("receipt_invalid_json: {err}")),
    };
    if parsed.get("action_id").and_then(serde_json::Value::as_str)
        != Some(record.action_id.as_str())
    {
        return Some("receipt_action_mismatch".to_string());
    }
    if let Some(scope) = parsed
        .get("branch_scope")
        .and_then(serde_json::Value::as_str)
    {
        if scope != record.branch_scope {
            return Some("receipt_scope_mismatch".to_string());
        }
    }
    if let Some(profile) = parsed
        .get("verification_profile")
        .and_then(serde_json::Value::as_str)
    {
        if profile != record.verification_profile {
            return Some("receipt_profile_mismatch".to_string());
        }
    }
    let receipt_policy = parsed
        .get("policy_sha256")
        .and_then(serde_json::Value::as_str);
    let legacy = forge_ci_common::native_policy::native_policy_sha256();
    if parsed.get("policy_sha256").is_some() && receipt_policy.is_none()
        || receipt_policy.unwrap_or(&legacy) != record.policy_sha256
    {
        return Some("receipt_policy_mismatch".to_string());
    }
    if parsed
        .get("cleanup_confirmed")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Some("receipt_cleanup_unconfirmed".to_string());
    }
    if parsed.get("status").and_then(serde_json::Value::as_str) != Some("passed") {
        return Some("receipt_status_failed".to_string());
    }
    record_stage1_receipt(fs, config, record, recorder, &parsed).err()
}

fn record_stage1_receipt(
    fs: &dyn FsOps,
    config: &ServiceConfig,
    record: &RunRecord,
    recorder: Option<&Stage1EvidenceRecorder>,
    receipt: &serde_json::Value,
) -> Result<(), String> {
    let stamp = receipt
        .get(STAGE1_STAMP_FIELD)
        .cloned()
        .map(Stage1Stamp::decode_stamp)
        .transpose()?;
    let capture = config
        .results_root
        .join(format!("{}.captured-request.json", record.action_id));
    let raw = match fs.read_bytes(capture) {
        Ok(raw) if raw.len() <= 65536 => raw,
        Err(FsError::NotFound(_)) if stamp.is_none() => return Ok(()),
        _ => return Err("stage1_request_capture_unavailable".into()),
    };
    let (request, expected) = NativeRequest::admit_packet(&raw)?;
    if stamp != expected {
        return Err("stage1_receipt_stamp_mismatch".into());
    }
    let Some(mut stamp) = stamp else {
        return Ok(());
    };
    let request_digest = format!("{:x}", Sha256::digest(&raw));
    if request.action_id != record.action_id
        || request.branch_scope != record.branch_scope
        || request.verification_profile != record.verification_profile
        || receipt["request_sha256"].as_str() != Some(&request_digest)
        || receipt["candidate_tree"].as_str() != Some(&stamp.candidate_tree_sha)
        || receipt["candidate_commit"].as_str() != Some(&stamp.candidate_commit)
        || receipt["correlation_id"].as_str() != Some(&stamp.orchestration_correlation_id)
    {
        return Err("stage1_receipt_identity_mismatch".into());
    }

    forge_ci_common::native_policy::native_stage_evidence(
        &record.branch_scope,
        &receipt["checks"],
        None,
    )
    .map_err(|error| format!("stage1_receipt_checks_invalid: {error}"))?;
    let recorder = recorder.ok_or("stage1_evidence_recorder_unavailable")?;
    let next_version = stamp
        .expected_version
        .checked_add(1)
        .ok_or("invalid_stage1_stamp")?;
    let next_seq = stamp
        .expected_last_seq
        .checked_add(1)
        .ok_or("invalid_stage1_stamp")?;
    // These are the fixed native Stage-1 suites enrolled by kernel management.
    // PostgreSQL independently checks suite, profile and policy on each append.
    for (rule, suite) in [
        (Stage1EvidenceRule::UnitTestRun, "unit"),
        (Stage1EvidenceRule::ComponentTestReport, "component"),
    ] {
        let locator = format!("stage1/{}/{suite}", stamp.action_id);
        let hash = Sha256::digest(locator.as_bytes());
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash[..16]);
        let sub_event_id = uuid::Builder::from_custom_bytes(bytes)
            .into_uuid()
            .to_string();
        let appended = recorder
            .record(
                &stamp,
                Stage1EvidenceDelivery {
                    rule,
                    sub_event_id,
                    idempotency_key: locator.clone(),
                    locator,
                    report: Stage1Report {
                        schema_version: 1,
                        policy_version: stamp.policy_version.clone(),
                        suite: suite.into(),
                        execution_profile: "stage1".into(),
                        candidate_tree_sha: stamp.candidate_tree_sha.clone(),
                        result: Stage1Verdict::Passed,
                    },
                },
            )
            .map_err(|error| format!("stage1_evidence_append_failed: {error}"))?;
        if rule == Stage1EvidenceRule::UnitTestRun {
            if appended.version != next_version || appended.seq != next_seq {
                return Err("stage1_evidence_append_head_mismatch".into());
            }
            stamp.expected_version = appended.version;
            stamp.expected_last_seq = appended.seq;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "engine_test.rs"]
mod tests;

#[cfg(test)]
mod stage1_receipt_tests {
    use super::*;
    use forge_ci_common::native_policy::{native_phases_for_scope, NATIVE_PROFILE};
    use forge_ci_common::stage1_evidence::{
        AppendStage1Evidence, Stage1AppendError, Stage1AppendReceipt, Stage1EvidenceAppend,
    };
    use forge_clients::boot::{register, CoreMode, FacadeConfig};
    use forge_clients::fs::MemoryFsClient;
    use forge_clients::process::{MemoryProcessSession, StreamKind};
    use forge_core::{bootstrap::Registry, provider::Factory};
    use serde_json::json;

    #[derive(Default)]
    struct AppendLog(Mutex<Vec<AppendStage1Evidence>>);

    impl Stage1EvidenceAppend for AppendLog {
        fn append(
            &self,
            command: &AppendStage1Evidence,
        ) -> Result<Stage1AppendReceipt, Stage1AppendError> {
            self.0.lock().unwrap().push(command.clone());
            Ok(Stage1AppendReceipt {
                version: command.binding.expected_version + 1,
                seq: command.binding.expected_last_seq + 1,
                authenticated_verifier: "forge-ci-verifier".into(),
                artifact_sha256: "c".repeat(64),
                frozen_policy_digest: "d".repeat(64),
            })
        }
    }

    #[test]
    fn supervisor_records_only_valid_successful_stamped_subprocess_receipts() {
        let fs = MemoryFsClient::new();
        let process = MemoryProcessSession::new();
        let facade_config = FacadeConfig::empty()
            .with_fs(CoreMode::Memory(fs.clone()))
            .with_process_session(CoreMode::Memory(process.clone()));
        let frozen = Registry::new()
            .register(register(facade_config).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), factory) = frozen.into_factories();
        let cfg = ServiceConfig::default_for_state_dir("/state", "test-token-0123456789");
        let results_root = cfg.results_root.clone();
        let log = Arc::new(AppendLog::default());
        let engine = SupervisorEngine::start_with_stage1_evidence(
            cfg,
            factory.create().unwrap(),
            Some(Stage1EvidenceRecorder::new(log.clone())),
        )
        .unwrap();
        let scope = "branch/feature-codex";
        let checks: Vec<_> = native_phases_for_scope(scope)
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
            .collect();
        for (index, exit, variant, status) in [
            (1, 0, "malformed", RunStatus::Failed),
            (2, 0, "missing", RunStatus::Failed),
            (3, 1, "denied", RunStatus::Failed),
            (4, 0, "legacy", RunStatus::Passed),
            (5, 0, "valid", RunStatus::Passed),
        ] {
            let action = format!("00000000-0000-4000-8000-{index:012}");
            let stamp = json!({
                "action_id": action,
                "orchestration_correlation_id": "00000000-0000-4000-8000-000000000010",
                "candidate_commit": "a".repeat(40),
                "candidate_tree_sha": "b".repeat(40),
                "policy_version": "stage1-1",
                "expected_version": 8,
                "expected_last_seq": 9,
                "expected_policy_digest": "d".repeat(64)
            });
            let mut packet = json!({
                "version": 4,
                "action_id": action,
                "workflow_id": action,
                "project_alias": "homelab",
                "candidate_commit": stamp["candidate_commit"],
                "candidate_tree": stamp["candidate_tree_sha"],
                "expected_main": "c".repeat(40),
                "gate_manifest_sha256": "manifest",
                "bundle_sha256": "e".repeat(64),
                "verification_profile": NATIVE_PROFILE,
                "correlation_id": stamp["orchestration_correlation_id"],
                "branch_scope": scope
            });
            if variant != "legacy" {
                packet[STAGE1_STAMP_FIELD] = stamp.clone();
            }
            let raw = serde_json::to_vec(&packet).unwrap();
            let mut receipt = json!({
                "action_id": action,
                "candidate_commit": packet["candidate_commit"],
                "candidate_tree": packet["candidate_tree"],
                "correlation_id": packet["correlation_id"],
                "branch_scope": scope,
                "verification_profile": NATIVE_PROFILE,
                "request_sha256": format!("{:x}", Sha256::digest(&raw)),
                "cleanup_confirmed": true,
                "status": if exit == 0 { "passed" } else { "failed" },
                "checks": checks
            });
            match variant {
                "valid" | "denied" => receipt[STAGE1_STAMP_FIELD] = stamp,
                "malformed" => receipt[STAGE1_STAMP_FIELD] = json!({"expected_version": "8"}),
                _ => {}
            }
            fs.seed_file(
                results_root.join(format!("{action}.captured-request.json")),
                raw,
            );
            fs.seed_file(
                results_root.join(format!("{action}.json")),
                serde_json::to_vec(&receipt).unwrap(),
            );
            process.push_session(
                vec![
                    (StreamKind::Stdout, StreamEvent::Eof),
                    (StreamKind::Stderr, StreamEvent::Eof),
                ],
                ExitStatus::Exited(exit),
            );
            let (run, _) = engine
                .submit(action, scope.into(), NATIVE_PROFILE.into(), None)
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let record = engine.get_by_run(run.run_number).unwrap();
                if record.status.is_terminal() {
                    assert_eq!(
                        record.status, status,
                        "{variant}: {:?}",
                        record.failure_reason
                    );
                    break;
                }
                assert!(Instant::now() < deadline, "run did not finish: {variant}");
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(
                log.0.lock().unwrap().len(),
                if variant == "valid" { 2 } else { 0 }
            );
        }
        engine.stop();
        let calls = log.0.lock().unwrap();
        assert_eq!(calls[0].rule, Stage1EvidenceRule::UnitTestRun);
        assert_eq!(calls[1].rule, Stage1EvidenceRule::ComponentTestReport);
        assert_eq!(
            (
                calls[0].binding.expected_version,
                calls[0].binding.expected_last_seq
            ),
            (8, 9)
        );
        assert_eq!(
            (
                calls[1].binding.expected_version,
                calls[1].binding.expected_last_seq
            ),
            (9, 10)
        );
    }
}
