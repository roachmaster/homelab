//! In-memory `DlqStorePort` double enforcing migration `0087`'s lease,
//! status, budget, and `unclaimed_pool` transition invariants.

use super::codec::valid_hex;
use super::{
    compute_settle_transition, ClaimedDefect, DefectStatus, DefectTier, DlqError, DlqRequest,
    DlqResponse,
};
use crate::branch_guardian::{Notification, OpenDefect};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// In-memory `branch_defects` row for offline component and BDD tests obeying
/// the exact `0087_branch_guardian_and_defects.sql` constraints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefectRecord {
    pub defect_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub guardian_turn_id: Uuid,
    pub failed_tier: DefectTier,
    pub healthy_anchor_oid: String,
    pub healthy_tree_sha: String,
    pub culprit_oid: String,
    pub author_agent: String,
    pub source_branch: String,
    pub repro_target: String,
    pub failure_summary: String,
    pub failure_artifact_sha256: String,
    pub status: DefectStatus,
    pub assigned_agent: Option<String>,
    pub lease_token: Option<Uuid>,
    pub lease_expires_at_unix_ms: Option<i64>,
    pub repair_attempts: u16,
    pub max_attempts: u16,
    pub no_progress_streak: u16,
    pub last_attempt_tree_sha: Option<String>,
    pub resolved_by_oid: Option<String>,
    pub created_at_unix_ms: i64,
}

impl DefectRecord {
    pub fn to_open_defect(&self) -> OpenDefect {
        OpenDefect {
            defect_id: self.defect_id,
            required_order: self.failed_tier.required_order(),
            repair_attempts: self.repair_attempts,
            max_attempts: self.max_attempts,
            culprit_oid: self.culprit_oid.clone(),
            repro_target: self.repro_target.clone(),
        }
    }
}

/// In-memory `DlqStorePort` double enforcing migration `0087`'s lease,
/// status, budget, and `unclaimed_pool` transition invariants.
#[derive(Clone)]
pub struct MemoryDlqStore {
    owner_id: String,
    state: Arc<Mutex<MemoryDlqState>>,
}

struct MemoryDlqState {
    now_unix_ms: i64,
    rows: BTreeMap<Uuid, DefectRecord>,
    outbox: Vec<Notification>,
    repair_commits: Vec<(Uuid, String, String)>,
}

impl MemoryDlqStore {
    pub fn new(owner_id: impl Into<String>, now_unix_ms: i64) -> Self {
        Self {
            owner_id: owner_id.into(),
            state: Arc::new(Mutex::new(MemoryDlqState {
                now_unix_ms,
                rows: BTreeMap::new(),
                outbox: Vec::new(),
                repair_commits: Vec::new(),
            })),
        }
    }

    pub fn advance_ms(&self, delta_ms: i64) {
        self.state.lock().unwrap().now_unix_ms += delta_ms;
    }

    pub fn insert(&self, record: DefectRecord) {
        self.state
            .lock()
            .unwrap()
            .rows
            .insert(record.defect_id, record);
    }

    pub fn get(&self, defect_id: Uuid) -> Option<DefectRecord> {
        self.state.lock().unwrap().rows.get(&defect_id).cloned()
    }

    pub fn outbox(&self) -> Vec<Notification> {
        self.state.lock().unwrap().outbox.clone()
    }

    pub fn repair_commits(&self) -> Vec<(Uuid, String, String)> {
        self.state.lock().unwrap().repair_commits.clone()
    }

    /// Return the highest-order open defect gating `(project_alias, branch)`
    /// (matching `source_branch` or an assigned peer agent's repair branch).
    pub fn open_defect_for_branch(&self, project_alias: &str, branch: &str) -> Option<OpenDefect> {
        let state = self.state.lock().unwrap();
        state
            .rows
            .values()
            .filter(|row| {
                let matches_branch = row.source_branch == branch
                    || (matches!(
                        row.status,
                        DefectStatus::Claimed | DefectStatus::VerifyingHighOrder
                    ) && row
                        .assigned_agent
                        .as_deref()
                        .is_some_and(|a| format!("refs/heads/feature/{a}") == branch));
                row.owner_id == self.owner_id
                    && row.project_alias == project_alias
                    && matches_branch
                    && row.status.is_quarantine_open()
            })
            .max_by_key(|row| (row.failed_tier.required_order_i16(), row.created_at_unix_ms))
            .map(DefectRecord::to_open_defect)
    }

    /// Apply a `PrecheckSettled(Fail)` transition on `defect_id`, mirroring
    /// the Main guardian settlement against `branch_defects`.
    pub fn record_precheck_failure(
        &self,
        defect_id: Uuid,
        candidate_tree_sha: Option<&str>,
    ) -> Result<DefectStatus, DlqError> {
        let mut state = self.state.lock().unwrap();
        let row = state
            .rows
            .get_mut(&defect_id)
            .ok_or_else(|| DlqError::NotFound("defect not found".into()))?;
        if !row.status.is_quarantine_open() {
            return Err(DlqError::NotFound(
                "open defect not found for precheck failure".into(),
            ));
        }
        row.repair_attempts = row.repair_attempts.saturating_add(1);
        row.lease_token = None;
        row.lease_expires_at_unix_ms = None;
        if let Some(tree) = candidate_tree_sha {
            if row.last_attempt_tree_sha.as_deref() == Some(tree) {
                row.no_progress_streak = (row.no_progress_streak + 1).min(2);
            } else {
                row.no_progress_streak = 0;
                row.last_attempt_tree_sha = Some(tree.to_owned());
            }
        }
        if row.repair_attempts >= row.max_attempts || row.no_progress_streak >= 2 {
            row.status = DefectStatus::UnclaimedPool;
            row.assigned_agent = None;
        } else {
            row.status = DefectStatus::Open;
        }
        Ok(row.status)
    }

    /// Resolve an open defect upon clean promotion on `main`.
    pub fn resolve_defect(&self, defect_id: Uuid, resolved_by_oid: &str) -> Result<(), DlqError> {
        if !valid_hex(resolved_by_oid, 40) {
            return Err(DlqError::Invalid("invalid resolved_by_oid".into()));
        }
        let mut state = self.state.lock().unwrap();
        let row = state
            .rows
            .get_mut(&defect_id)
            .ok_or_else(|| DlqError::NotFound("defect not found".into()))?;
        row.status = DefectStatus::Resolved;
        row.lease_token = None;
        row.lease_expires_at_unix_ms = None;
        row.resolved_by_oid = Some(resolved_by_oid.to_owned());
        Ok(())
    }
}

impl IoClient for MemoryDlqStore {
    type Request = DlqRequest;
    type Response = DlqResponse;
    type Error = DlqError;

    fn execute(&self, request: DlqRequest) -> Result<DlqResponse, DlqError> {
        match request {
            DlqRequest::Claim(req) => {
                req.validate()?;
                let mut state = self.state.lock().unwrap();
                let now = state.now_unix_ms;
                let candidate_id = state
                    .rows
                    .values()
                    .filter(|row| {
                        row.owner_id == self.owner_id
                            && req
                                .project_alias
                                .as_deref()
                                .is_none_or(|p| row.project_alias == p)
                            && req.defect_id.is_none_or(|id| row.defect_id == id)
                            && is_row_claimable(row, &req.agent, now)
                    })
                    .min_by_key(|row| {
                        let priority = match row.status {
                            DefectStatus::Open => 0u8,
                            DefectStatus::Claimed => 1u8,
                            DefectStatus::UnclaimedPool => 2u8,
                            _ => 3u8,
                        };
                        (priority, row.created_at_unix_ms, row.defect_id)
                    })
                    .map(|row| row.defect_id);
                let Some(id) = candidate_id else {
                    return Ok(DlqResponse::Claimed(None));
                };
                let lease_token = Uuid::new_v4();
                let lease_expires_at_unix_ms = now + i64::from(req.lease_ttl_secs) * 1000;
                let row = state.rows.get_mut(&id).unwrap();
                row.status = DefectStatus::Claimed;
                row.assigned_agent = Some(req.agent);
                row.lease_token = Some(lease_token);
                row.lease_expires_at_unix_ms = Some(lease_expires_at_unix_ms);
                Ok(DlqResponse::Claimed(Some(ClaimedDefect {
                    defect_id: row.defect_id,
                    owner_id: row.owner_id.clone(),
                    project_alias: row.project_alias.clone(),
                    guardian_turn_id: row.guardian_turn_id,
                    failed_tier: row.failed_tier,
                    required_order: row.failed_tier.required_order(),
                    healthy_anchor_oid: row.healthy_anchor_oid.clone(),
                    healthy_tree_sha: row.healthy_tree_sha.clone(),
                    culprit_oid: row.culprit_oid.clone(),
                    author_agent: row.author_agent.clone(),
                    source_branch: row.source_branch.clone(),
                    repro_target: row.repro_target.clone(),
                    failure_summary: row.failure_summary.clone(),
                    failure_artifact_sha256: row.failure_artifact_sha256.clone(),
                    assigned_agent: row.assigned_agent.clone().unwrap(),
                    lease_token,
                    lease_expires_at_unix_ms,
                    repair_attempts: row.repair_attempts,
                    max_attempts: row.max_attempts,
                    no_progress_streak: row.no_progress_streak,
                    last_attempt_tree_sha: row.last_attempt_tree_sha.clone(),
                })))
            }
            DlqRequest::Settle(req) => {
                req.validate()?;
                let mut state = self.state.lock().unwrap();
                let now = state.now_unix_ms;
                let Some(existing) = state.rows.get(&req.defect_id).cloned() else {
                    return Err(DlqError::NotFound("defect not found".into()));
                };
                if existing.owner_id != self.owner_id {
                    return Err(DlqError::NotFound("defect not found".into()));
                }
                if existing.status != DefectStatus::Claimed
                    || existing.assigned_agent.as_deref() != Some(req.agent.as_str())
                    || existing.lease_token != Some(req.lease_token)
                {
                    return Err(DlqError::LeaseMismatch(
                        "defect lease token or assigned agent does not match".into(),
                    ));
                }
                if existing
                    .lease_expires_at_unix_ms
                    .is_none_or(|exp| exp <= now)
                {
                    return Err(DlqError::LeaseExpired("defect lease has expired".into()));
                }
                let transition = compute_settle_transition(&existing, &req.outcome)?;
                let row = state.rows.get_mut(&req.defect_id).unwrap();
                row.status = transition.status;
                row.assigned_agent = transition.assigned_agent.clone();
                row.lease_token = None;
                row.lease_expires_at_unix_ms = None;
                row.repair_attempts = transition.repair_attempts;
                row.no_progress_streak = transition.no_progress_streak;
                row.last_attempt_tree_sha = transition.last_attempt_tree_sha.clone();
                if let Some(commit) = &transition.repair_commit_oid {
                    let tree = transition.last_attempt_tree_sha.clone().unwrap_or_default();
                    state
                        .repair_commits
                        .push((req.defect_id, commit.clone(), tree));
                }
                if let Some(notice) = &transition.notification {
                    state.outbox.push(notice.clone());
                }
                Ok(DlqResponse::Settled(transition))
            }
        }
    }
}

fn is_row_claimable(row: &DefectRecord, agent: &str, now_unix_ms: i64) -> bool {
    match row.status {
        DefectStatus::Open => {
            row.assigned_agent.as_deref() == Some(agent)
                || (row.assigned_agent.is_none() && row.author_agent == agent)
        }
        DefectStatus::UnclaimedPool => true,
        DefectStatus::Claimed => {
            row.lease_expires_at_unix_ms
                .is_some_and(|exp| exp <= now_unix_ms)
                && (row.author_agent == agent
                    || row.assigned_agent.as_deref() == Some(agent)
                    || row.assigned_agent.as_deref() != Some(row.author_agent.as_str())
                    || row.repair_attempts >= row.max_attempts
                    || row.no_progress_streak >= 2)
        }
        DefectStatus::VerifyingHighOrder | DefectStatus::Resolved | DefectStatus::Escalated => {
            false
        }
    }
}
