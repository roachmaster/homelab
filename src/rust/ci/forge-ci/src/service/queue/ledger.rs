//! Durable single-slot FIFO queue and monotonic run-number ledger over `FsOps`.

use crate::service::manifest::{build_manifest_for_policy, validate_manifest_hash};
use forge_clients::fs::{FsError, FsOps, FsRequest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const LEDGER_VERSION: u32 = 1;
const LEDGER_FILENAME: &str = "ledger.json";

/// Lifecycle status of a verification run in the FIFO queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Passed,
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
}

impl RunStatus {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// Fail-closed verification verdict for a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pending,
    Passed,
    Failed,
}

/// Shadow-mode parity result comparing a service run against Jenkins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ShadowComparison {
    #[default]
    NotCompared,
    Matched {
        jenkins_build: Option<u64>,
    },
    Diverged {
        jenkins_build: Option<u64>,
        differences: Vec<String>,
    },
}

/// Observed Jenkins verdict supplied by a shadow caller for parity checking.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JenkinsShadowVerdict {
    pub build_number: Option<u64>,
    pub result: String,
    pub cleanup_confirmed: bool,
    pub branch_scope: Option<String>,
}

/// Persistent ledger record for a single verification run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_number: u64,
    pub action_id: String,
    pub branch_scope: String,
    pub verification_profile: String,
    pub gate_manifest_sha256: String,
    pub gate_profile_ref: String,
    pub policy_sha256: String,
    pub status: RunStatus,
    pub verdict: Verdict,
    pub cleanup_confirmed: bool,
    pub exit_code: Option<i32>,
    pub failure_reason: Option<String>,
    pub output_sha256: Option<String>,
    pub output_bytes: usize,
    pub output_truncated: bool,
    pub log_file: Option<String>,
    pub submitted_at_ms: u64,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
    pub shadow: ShadowComparison,
}

/// Typed submission request admitted into the durable ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnqueueRequest {
    pub action_id: String,
    pub branch_scope: String,
    pub verification_profile: String,
    pub supplied_manifest_sha256: Option<String>,
    pub now_ms: u64,
}

/// Serialized on-disk ledger snapshot (`ledger.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerState {
    pub version: u32,
    pub next_run_number: u64,
    pub queue: VecDeque<u64>,
    pub runs: BTreeMap<u64, RunRecord>,
    pub action_index: BTreeMap<String, u64>,
}

impl Default for LedgerState {
    fn default() -> Self {
        Self {
            version: LEDGER_VERSION,
            next_run_number: 1,
            queue: VecDeque::new(),
            runs: BTreeMap::new(),
            action_index: BTreeMap::new(),
        }
    }
}

/// Errors emitted by [`DurableLedger`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerError {
    InvalidRequest(String),
    Conflict(String),
    NotFound(String),
    Storage(String),
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(msg)
            | Self::Conflict(msg)
            | Self::NotFound(msg)
            | Self::Storage(msg) => f.write_str(msg),
        }
    }
}

impl Error for LedgerError {}

impl From<FsError> for LedgerError {
    fn from(err: FsError) -> Self {
        Self::Storage(err.to_string())
    }
}

/// Durable FIFO queue and monotonic run-number ledger.
pub struct DurableLedger {
    state_dir: PathBuf,
    ledger_path: PathBuf,
    state: LedgerState,
}

impl DurableLedger {
    pub(crate) fn empty(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_path_buf(),
            ledger_path: state_dir.join(LEDGER_FILENAME),
            state: LedgerState::default(),
        }
    }

    /// Load `ledger.json` from `state_dir` via `fs`, recovering any mid-flight `Running`
    /// entry fail-closed as `Interrupted` while preserving all `Queued` runs in FIFO order.
    pub fn load_or_init(fs: &dyn FsOps, state_dir: &Path) -> Result<Self, LedgerError> {
        let ledger_path = state_dir.join(LEDGER_FILENAME);
        let mut ledger = if fs.exists(ledger_path.clone())? {
            let raw = fs.read_bytes(ledger_path.clone())?;
            let mut state: LedgerState = serde_json::from_slice(&raw)
                .map_err(|err| LedgerError::Storage(format!("corrupt ledger.json: {err}")))?;
            if state.version != LEDGER_VERSION {
                return Err(LedgerError::Storage(format!(
                    "unsupported ledger version: {}",
                    state.version
                )));
            }
            let min_next = state
                .runs
                .keys()
                .next_back()
                .map(|max_run| max_run + 1)
                .unwrap_or(1);
            if state.next_run_number < min_next {
                state.next_run_number = min_next;
            }
            let mut recovered = false;
            for record in state.runs.values_mut() {
                if record.status == RunStatus::Running {
                    record.status = RunStatus::Interrupted;
                    record.verdict = Verdict::Failed;
                    record.cleanup_confirmed = false;
                    if record.failure_reason.is_none() {
                        record.failure_reason = Some("interrupted_by_restart".to_string());
                    }
                    recovered = true;
                }
            }
            state.queue.retain(|run| {
                state
                    .runs
                    .get(run)
                    .is_some_and(|r| r.status == RunStatus::Queued)
            });
            let instance = Self {
                state_dir: state_dir.to_path_buf(),
                ledger_path,
                state,
            };
            if recovered {
                instance.persist(fs)?;
            }
            instance
        } else {
            let instance = Self::empty(state_dir);
            instance.persist(fs)?;
            instance
        };
        let _ = &mut ledger;
        Ok(ledger)
    }

    pub fn next_run_number(&self) -> u64 {
        self.state.next_run_number
    }

    pub fn queue_len(&self) -> usize {
        self.state.queue.len()
    }

    pub fn active_run(&self) -> Option<u64> {
        self.state
            .runs
            .values()
            .find(|r| r.status == RunStatus::Running)
            .map(|r| r.run_number)
    }

    /// Assign a strictly monotonic run number and persist atomically before acknowledging.
    pub fn enqueue(
        &mut self,
        fs: &dyn FsOps,
        req: EnqueueRequest,
    ) -> Result<(RunRecord, bool), LedgerError> {
        self.enqueue_for_policy(
            fs,
            req,
            &forge_ci_common::native_policy::native_policy_sha256(),
        )
    }

    pub(crate) fn enqueue_for_policy(
        &mut self,
        fs: &dyn FsOps,
        req: EnqueueRequest,
        policy_sha256: &str,
    ) -> Result<(RunRecord, bool), LedgerError> {
        let parsed = Uuid::parse_str(&req.action_id).map_err(|_| {
            LedgerError::InvalidRequest("action_id must be a canonical UUID".into())
        })?;
        let canonical_action = parsed.hyphenated().to_string();
        if req.action_id != canonical_action {
            return Err(LedgerError::InvalidRequest(
                "action_id must be canonical lowercase hyphenated UUID".into(),
            ));
        }

        let contract =
            build_manifest_for_policy(&req.verification_profile, &req.branch_scope, policy_sha256)
                .map_err(|err| LedgerError::InvalidRequest(err.to_string()))?;
        validate_manifest_hash(&contract, req.supplied_manifest_sha256.as_deref())
            .map_err(|err| LedgerError::InvalidRequest(err.to_string()))?;

        if let Some(&existing_run) = self.state.action_index.get(&canonical_action) {
            if let Some(existing) = self.state.runs.get(&existing_run) {
                if existing.branch_scope != contract.branch_scope
                    || existing.verification_profile != contract.verification_profile
                    || existing.gate_manifest_sha256 != contract.gate_manifest_sha256
                {
                    return Err(LedgerError::Conflict(format!(
                        "action_id {canonical_action} already exists with different parameters"
                    )));
                }
                return Ok((existing.clone(), false));
            }
        }

        let run_number = self.state.next_run_number;
        self.state.next_run_number += 1;

        let record = RunRecord {
            run_number,
            action_id: canonical_action.clone(),
            branch_scope: contract.branch_scope,
            verification_profile: contract.verification_profile,
            gate_manifest_sha256: contract.gate_manifest_sha256,
            gate_profile_ref: contract.gate_profile_ref,
            policy_sha256: contract.policy_sha256,
            status: RunStatus::Queued,
            verdict: Verdict::Pending,
            cleanup_confirmed: false,
            exit_code: None,
            failure_reason: None,
            output_sha256: None,
            output_bytes: 0,
            output_truncated: false,
            log_file: None,
            submitted_at_ms: req.now_ms,
            started_at_ms: None,
            finished_at_ms: None,
            shadow: ShadowComparison::NotCompared,
        };

        self.state.action_index.insert(canonical_action, run_number);
        self.state.queue.push_back(run_number);
        self.state.runs.insert(run_number, record.clone());
        self.persist(fs)?;
        Ok((record, true))
    }

    /// Pop the next queued run in FIFO order and mark it `Running`.
    pub fn dequeue_next(
        &mut self,
        fs: &dyn FsOps,
        started_at_ms: u64,
    ) -> Result<Option<RunRecord>, LedgerError> {
        while let Some(run_number) = self.state.queue.pop_front() {
            if let Some(record) = self.state.runs.get_mut(&run_number) {
                if record.status == RunStatus::Queued {
                    record.status = RunStatus::Running;
                    record.started_at_ms = Some(started_at_ms);
                    let cloned = record.clone();
                    self.persist(fs)?;
                    return Ok(Some(cloned));
                }
            }
        }
        Ok(None)
    }

    /// Persist the final execution outcome for a run.
    pub fn mark_finished(
        &mut self,
        fs: &dyn FsOps,
        run_number: u64,
        update: RunCompletion,
    ) -> Result<RunRecord, LedgerError> {
        let record = self
            .state
            .runs
            .get_mut(&run_number)
            .ok_or_else(|| LedgerError::NotFound(format!("run {run_number} not found")))?;
        record.status = update.status;
        record.verdict = update.verdict;
        record.cleanup_confirmed = update.cleanup_confirmed;
        record.exit_code = update.exit_code;
        record.failure_reason = update.failure_reason;
        record.output_sha256 = update.output_sha256;
        record.output_bytes = update.output_bytes;
        record.output_truncated = update.output_truncated;
        record.log_file = update.log_file;
        record.finished_at_ms = Some(update.finished_at_ms);
        let cloned = record.clone();
        self.persist(fs)?;
        Ok(cloned)
    }

    /// Cancel a `Queued` run immediately; returns `Some(record)` if cancelled in queue,
    /// or `Ok(None)` if the run is currently `Running` and must be cancelled by the supervisor.
    pub fn try_cancel_queued(
        &mut self,
        fs: &dyn FsOps,
        run_number: u64,
        now_ms: u64,
    ) -> Result<(RunRecord, bool), LedgerError> {
        let record = self
            .state
            .runs
            .get_mut(&run_number)
            .ok_or_else(|| LedgerError::NotFound(format!("run {run_number} not found")))?;
        match record.status {
            RunStatus::Queued => {
                record.status = RunStatus::Cancelled;
                record.verdict = Verdict::Failed;
                record.cleanup_confirmed = true;
                record.failure_reason = Some("cancelled_before_start".into());
                record.finished_at_ms = Some(now_ms);
                let cloned = record.clone();
                self.state.queue.retain(|&n| n != run_number);
                self.persist(fs)?;
                Ok((cloned, true))
            }
            RunStatus::Running => Ok((record.clone(), false)),
            _ => Ok((record.clone(), false)),
        }
    }

    pub fn record_shadow_comparison(
        &mut self,
        fs: &dyn FsOps,
        run_number: u64,
        jenkins: &JenkinsShadowVerdict,
    ) -> Result<RunRecord, LedgerError> {
        let record = self
            .state
            .runs
            .get_mut(&run_number)
            .ok_or_else(|| LedgerError::NotFound(format!("run {run_number} not found")))?;
        record.shadow = compare_with_jenkins(record, jenkins);
        let cloned = record.clone();
        self.persist(fs)?;
        Ok(cloned)
    }

    pub fn get_by_run(&self, run_number: u64) -> Option<RunRecord> {
        self.state.runs.get(&run_number).cloned()
    }

    pub fn get_by_action(&self, action_id: &str) -> Option<RunRecord> {
        self.state
            .action_index
            .get(action_id)
            .and_then(|num| self.state.runs.get(num))
            .cloned()
    }

    pub fn history(
        &self,
        limit: usize,
        branch_scope: Option<&str>,
        status: Option<RunStatus>,
    ) -> Vec<RunRecord> {
        self.state
            .runs
            .values()
            .rev()
            .filter(|r| branch_scope.is_none_or(|s| r.branch_scope == s))
            .filter(|r| status.is_none_or(|st| r.status == st))
            .take(limit)
            .cloned()
            .collect()
    }

    fn persist(&self, fs: &dyn FsOps) -> Result<(), LedgerError> {
        let encoded = serde_json::to_vec_pretty(&self.state)
            .map_err(|err| LedgerError::Storage(format!("serialize ledger.json: {err}")))?;
        let tmp_path = self
            .state_dir
            .join(format!("ledger.json.tmp.{}", Uuid::new_v4()));
        fs.write_bytes(tmp_path.clone(), encoded)?;
        fs.execute(FsRequest::Rename {
            from: tmp_path,
            to: self.ledger_path.clone(),
        })?;
        Ok(())
    }
}

/// Terminal outcome fields recorded when a run finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunCompletion {
    pub status: RunStatus,
    pub verdict: Verdict,
    pub cleanup_confirmed: bool,
    pub exit_code: Option<i32>,
    pub failure_reason: Option<String>,
    pub output_sha256: Option<String>,
    pub output_bytes: usize,
    pub output_truncated: bool,
    pub log_file: Option<String>,
    pub finished_at_ms: u64,
}

/// Pure parity check comparing a microservice [`RunRecord`] against a Jenkins observation.
pub fn compare_with_jenkins(
    record: &RunRecord,
    jenkins: &JenkinsShadowVerdict,
) -> ShadowComparison {
    let mut differences = Vec::new();
    let expected_verdict = if jenkins.result == "SUCCESS" && jenkins.cleanup_confirmed {
        Verdict::Passed
    } else {
        Verdict::Failed
    };
    if record.verdict != expected_verdict {
        differences.push(format!(
            "verdict mismatch: service={:?}, jenkins={:?} (result={}, cleanup_confirmed={})",
            record.verdict, expected_verdict, jenkins.result, jenkins.cleanup_confirmed
        ));
    }
    if record.cleanup_confirmed != jenkins.cleanup_confirmed {
        differences.push(format!(
            "cleanup_confirmed mismatch: service={}, jenkins={}",
            record.cleanup_confirmed, jenkins.cleanup_confirmed
        ));
    }
    if let Some(scope) = &jenkins.branch_scope {
        if scope != &record.branch_scope {
            differences.push(format!(
                "branch_scope mismatch: service={}, jenkins={}",
                record.branch_scope, scope
            ));
        }
    }
    if differences.is_empty() {
        ShadowComparison::Matched {
            jenkins_build: jenkins.build_number,
        }
    } else {
        ShadowComparison::Diverged {
            jenkins_build: jenkins.build_number,
            differences,
        }
    }
}

#[cfg(test)]
#[path = "ledger_test.rs"]
mod tests;
