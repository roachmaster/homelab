//! Typed worker claims, lease operations, and result publication.

#[path = "worker_workspace_reservation.rs"]
mod workspace_reservation;

use crate::error::AdapterError;
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    consumer::{ClaimDisposition, ClaimTask},
    DeliveryError,
};
use forge_work::worker::lease::Lease;
use serde_json::Value;
use std::cell::RefCell;
use uuid::Uuid;
pub(super) use workspace_reservation::WorkspaceReservation;

fn req_str(payload: &Value, field: &str) -> Result<String, AdapterError> {
    payload
        .get(field)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| AdapterError::Protocol(format!("{field} missing")))
}

fn opt_str(payload: &Value, field: &str) -> Option<String> {
    payload
        .get(field)
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

fn req_uuid(payload: &Value, field: &str) -> Result<Uuid, AdapterError> {
    let text = req_str(payload, field)?;
    Uuid::parse_str(&text).map_err(|_| AdapterError::Protocol(format!("{field} invalid")))
}

fn opt_uuid(payload: &Value, field: &str) -> Option<Uuid> {
    payload
        .get(field)
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// A claimed attempt: the pair (attempt_id, attempt_token). Explicit value, never a Drop guard; it expires server-side on its own schedule.
///
/// Mirrors the Python Lease (work_worker_store.claim): the required fields
/// plus the optional resume / feedback / repair / workflow context the
/// claim payload carries when the task was queued for one of those flows.
/// `recipe` stays a JSON document on purpose: it is the pinned recipe
/// catalog document, whose schema is owned by the identity catalog;
/// Rust-side code addresses recipes by digest (see forge-work).
#[derive(Debug, Clone)]
pub struct Claim {
    pub task_id: String,
    pub project_alias: String,
    pub base_revision: String,
    pub mode: String,
    pub agent_profile: String,
    pub prompt: String,
    pub acceptance_criteria: String,
    pub recipe: serde_json::Value,
    pub attempt_id: Uuid,
    pub attempt_token: Uuid,
    pub worker_id: String,
    pub incarnation: Uuid,
    pub lease_expires_at: String,
    pub deadline_at: String,
    pub unit_name: String,
    /// The task kind ("feature" unless the schema-53 read_defect
    /// probe in claim() reports a defect task).
    pub task_kind: String,
    /// The defect document for a defect task.
    pub defect: Option<serde_json::Value>,
    pub resume_workspace_digest: Option<String>,
    pub resume_attempt_id: Option<Uuid>,
    pub plan_decision_id: Option<Uuid>,
    pub feedback_id: Option<Uuid>,
    pub feedback_sha256: Option<String>,
    pub repair_source_review_id: Option<Uuid>,
    pub repair_candidate_commit: Option<String>,
    pub scope_plan_decision_id: Option<Uuid>,
    pub parent_task_id: Option<Uuid>,
    pub workflow_id: Option<Uuid>,
    pub workflow_review_id: Option<Uuid>,
    pub review_target_sha256: Option<String>,
    pub workflow_feedback_review_id: Option<Uuid>,
    pub workflow_feedback_sha256: Option<String>,
}

impl Claim {
    /// Decode a claim without normalizing malformed continuation authority
    /// into an absent field. Optional null remains absent; supplied identities
    /// must already be canonical before the typed lease contract runs.
    pub fn from_json(payload: serde_json::Value) -> Result<Claim, AdapterError> {
        for field in [
            "attempt_id",
            "attempt_token",
            "incarnation",
            "resume_attempt_id",
            "plan_decision_id",
            "feedback_id",
            "repair_source_review_id",
            "scope_plan_decision_id",
            "parent_task_id",
            "workflow_id",
            "workflow_review_id",
            "workflow_feedback_review_id",
        ] {
            if let Some(value) = payload.get(field).filter(|value| !value.is_null()) {
                let text = value
                    .as_str()
                    .ok_or_else(|| AdapterError::Protocol(format!("{field} invalid")))?;
                if Uuid::parse_str(text)
                    .ok()
                    .is_none_or(|id| id.to_string() != text)
                {
                    return Err(AdapterError::Protocol(format!("{field} invalid")));
                }
            }
        }
        for field in [
            "resume_workspace_digest",
            "feedback_sha256",
            "repair_candidate_commit",
            "review_target_sha256",
            "workflow_feedback_sha256",
        ] {
            if payload
                .get(field)
                .is_some_and(|value| !value.is_null() && !value.is_string())
            {
                return Err(AdapterError::Protocol(format!("{field} invalid")));
            }
        }
        Ok(Claim {
            task_id: req_str(&payload, "task_id")?,
            project_alias: req_str(&payload, "project_alias")?,
            base_revision: req_str(&payload, "base_revision")?,
            mode: req_str(&payload, "mode")?,
            agent_profile: req_str(&payload, "agent_profile")?,
            prompt: req_str(&payload, "prompt")?,
            acceptance_criteria: req_str(&payload, "acceptance_criteria")?,
            recipe: payload
                .get("recipe")
                .cloned()
                .ok_or_else(|| AdapterError::Protocol("recipe missing".to_string()))?,
            attempt_id: req_uuid(&payload, "attempt_id")?,
            attempt_token: req_uuid(&payload, "attempt_token")?,
            worker_id: req_str(&payload, "worker_id")?,
            incarnation: req_uuid(&payload, "incarnation")?,
            lease_expires_at: req_str(&payload, "lease_expires_at")?,
            deadline_at: req_str(&payload, "deadline_at")?,
            unit_name: req_str(&payload, "unit_name")?,
            task_kind: "feature".to_string(),
            defect: None,
            resume_workspace_digest: opt_str(&payload, "resume_workspace_digest"),
            resume_attempt_id: opt_uuid(&payload, "resume_attempt_id"),
            plan_decision_id: opt_uuid(&payload, "plan_decision_id"),
            feedback_id: opt_uuid(&payload, "feedback_id"),
            feedback_sha256: opt_str(&payload, "feedback_sha256"),
            repair_source_review_id: opt_uuid(&payload, "repair_source_review_id"),
            repair_candidate_commit: opt_str(&payload, "repair_candidate_commit"),
            scope_plan_decision_id: opt_uuid(&payload, "scope_plan_decision_id"),
            parent_task_id: opt_uuid(&payload, "parent_task_id"),
            workflow_id: opt_uuid(&payload, "workflow_id"),
            workflow_review_id: opt_uuid(&payload, "workflow_review_id"),
            review_target_sha256: opt_str(&payload, "review_target_sha256"),
            workflow_feedback_review_id: opt_uuid(&payload, "workflow_feedback_review_id"),
            workflow_feedback_sha256: opt_str(&payload, "workflow_feedback_sha256"),
        })
    }
}

/// One advertised project: exact keys {alias, base_revision} (Python
/// WorkerDB.advertise validates the entry shape before the call).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisedProject {
    pub alias: String,
    pub base_revision: Option<String>,
}

impl AdvertisedProject {
    pub fn to_json(&self) -> Value {
        serde_json::json!({"alias": self.alias, "base_revision": self.base_revision})
    }
}

/// One advertised profile: exact keys {alias, backend, model, modes}.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisedProfile {
    pub alias: String,
    pub backend: String,
    pub model: String,
    pub modes: Vec<String>,
}

impl AdvertisedProfile {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "alias": self.alias,
            "backend": self.backend,
            "model": self.model,
            "modes": self.modes,
        })
    }
}

/// The result manifest an awaiting_review publish declares: exact keys
/// {sha256, byte_count, chunk_count} (Python _validate_manifest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultManifest {
    pub sha256: String,
    pub byte_count: i64,
    pub chunk_count: i64,
}

impl ResultManifest {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "sha256": self.sha256,
            "byte_count": self.byte_count,
            "chunk_count": self.chunk_count,
        })
    }
}

/// Proof that the attempt's systemd scope stopped: exact keys
/// {unit_name, scope_stopped, source, checked_at} (Python
/// _validate_stop_proof; source is "systemd" for real proofs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopProof {
    pub unit_name: String,
    pub scope_stopped: bool,
    pub source: String,
    pub checked_at: String,
}

impl StopProof {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "unit_name": self.unit_name,
            "scope_stopped": self.scope_stopped,
            "source": self.source,
            "checked_at": self.checked_at,
        })
    }
}

/// The result block inside a publish receipt (present when a manifest
/// was published).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishResult {
    pub attempt_id: Uuid,
    pub sha256: String,
    pub byte_count: i64,
    pub chunk_count: i64,
}

impl PublishResult {
    pub fn from_json(payload: &Value) -> Result<PublishResult, AdapterError> {
        Ok(PublishResult {
            attempt_id: req_uuid(payload, "attempt_id")?,
            sha256: req_str(payload, "sha256")?,
            byte_count: payload
                .get("byte_count")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| AdapterError::Protocol("byte_count missing".to_string()))?,
            chunk_count: payload
                .get("chunk_count")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| AdapterError::Protocol("chunk_count missing".to_string()))?,
        })
    }
}

/// The receipt forge_coding_worker_api.publish returns (0010 migration):
/// {task_id, project_alias, attempt_id, outcome, outcome_digest,
/// revision, status, result}.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishReceipt {
    pub task_id: Uuid,
    pub project_alias: String,
    pub attempt_id: Uuid,
    pub outcome: String,
    pub outcome_digest: String,
    pub revision: i64,
    pub status: String,
    pub result: Option<PublishResult>,
}

impl PublishReceipt {
    pub fn from_json(payload: serde_json::Value) -> Result<PublishReceipt, AdapterError> {
        let result = match payload.get("result") {
            None | Some(Value::Null) => None,
            Some(block) => Some(PublishResult::from_json(block)?),
        };
        Ok(PublishReceipt {
            task_id: req_uuid(&payload, "task_id")?,
            project_alias: req_str(&payload, "project_alias")?,
            attempt_id: req_uuid(&payload, "attempt_id")?,
            outcome: req_str(&payload, "outcome")?,
            outcome_digest: req_str(&payload, "outcome_digest")?,
            revision: payload
                .get("revision")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| AdapterError::Protocol("revision missing".to_string()))?,
            status: req_str(&payload, "status")?,
            result,
        })
    }
}

/// The terminal state an attempt publishes: completed work awaiting review, failure, or needs-reconcile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewStatus {
    Renewed,
    LeaseExpired,
    DeadlineExceeded,
    TaskCancelled,
    TaskGone,
}

impl RenewStatus {
    /// Accepts exactly the five statuses and rejects anything else as Protocol.
    pub fn parse(text: &str) -> Result<RenewStatus, AdapterError> {
        match text {
            "renewed" => Ok(RenewStatus::Renewed),
            "lease_expired" => Ok(RenewStatus::LeaseExpired),
            "deadline_exceeded" => Ok(RenewStatus::DeadlineExceeded),
            "task_cancelled" => Ok(RenewStatus::TaskCancelled),
            "task_gone" => Ok(RenewStatus::TaskGone),
            _ => Err(AdapterError::Protocol(format!("unknown status: {}", text))),
        }
    }
}

/// renew_deadline's typed result (M47): {status, deadline_at, extended};
/// deadline_at is an RFC 3339 string when renewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewDeadline {
    pub status: RenewStatus,
    pub deadline_at: Option<String>,
    pub extended: bool,
}

impl RenewDeadline {
    pub fn from_json(payload: serde_json::Value) -> Result<RenewDeadline, AdapterError> {
        let status_text = req_str(&payload, "status")?;
        Ok(RenewDeadline {
            status: RenewStatus::parse(&status_text)?,
            deadline_at: opt_str(&payload, "deadline_at"),
            extended: payload
                .get("extended")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        })
    }
}

/// Typed calls over forge_coding_worker_api, one function per method, mirroring WorkerDB's worker role.
pub struct WorkerApi {
    session: crate::dao::DatabaseSession,
}

/// Binds notification claims to the worker identity that was just advertised.
pub struct PgTaskClaim<'a> {
    worker: RefCell<&'a mut WorkerApi>,
    worker_id: &'a str,
    incarnation: Uuid,
    allowed_profiles: &'a [String],
}

impl<'a> PgTaskClaim<'a> {
    pub fn new(
        worker: &'a mut WorkerApi,
        worker_id: &'a str,
        incarnation: Uuid,
        allowed_profiles: &'a [String],
    ) -> Self {
        Self {
            worker: RefCell::new(worker),
            worker_id,
            incarnation,
            allowed_profiles,
        }
    }
}

impl IoClient for PgTaskClaim<'_> {
    type Request = ClaimTask;
    type Response = ClaimDisposition<Lease>;
    type Error = DeliveryError;

    fn execute(&self, request: ClaimTask) -> Result<Self::Response, DeliveryError> {
        self.worker
            .borrow_mut()
            .claim_dispatch(
                self.worker_id,
                self.incarnation,
                self.allowed_profiles,
                request,
            )
            .map_err(|error| match error {
                AdapterError::Unavailable(reason) => DeliveryError::Unavailable(reason),
                error => DeliveryError::Store(error.to_string()),
            })
    }
}

fn decode_claim(tx: &mut crate::tx::Tx<'_, '_>, payload: Value) -> Result<Claim, AdapterError> {
    let mut claim = Claim::from_json(payload)?;
    // The defect metadata rides a separate schema-53 read. Probe for the
    // function and keep the feature/None defaults when it is absent.
    let has_read_defect = tx.call_bool(
        "SELECT to_regprocedure($1) IS NOT NULL",
        &[&"forge_coding_worker_api.read_defect(uuid,uuid)"],
    )?;
    if has_read_defect {
        if let Some(metadata) = tx.call_json(
            "SELECT forge_coding_worker_api.read_defect($1, $2)",
            &[&claim.attempt_id, &claim.attempt_token],
        )? {
            if let Some(kind) = metadata.get("task_kind").and_then(Value::as_str) {
                claim.task_kind = kind.to_owned();
            }
            claim.defect = metadata
                .get("defect")
                .cloned()
                .filter(|value| !value.is_null());
        }
    }
    forge_work::worker::worker::validate_lease(&crate::worker_adapter::claim_to_lease(
        claim.clone(),
    ))
    .map_err(|_| AdapterError::Protocol("Invalid claimed coding lease".into()))?;
    Ok(claim)
}

impl WorkerApi {
    /// Creates a new WorkerApi instance.
    pub fn new(session: crate::dao::DatabaseSession) -> Self {
        WorkerApi { session }
    }

    /// Advertises the worker to the server.
    pub fn advertise(
        &mut self,
        worker_id: &str,
        incarnation: Uuid,
        projects: &[AdvertisedProject],
        profiles: &[AdvertisedProfile],
        policy_digest: &str,
    ) -> Result<(), AdapterError> {
        let projects_json = Value::Array(projects.iter().map(AdvertisedProject::to_json).collect());
        let profiles_json = Value::Array(profiles.iter().map(AdvertisedProfile::to_json).collect());
        self.session.call_void(
            "SELECT forge_coding_worker_api.advertise($1, $2, $3, $4, $5)",
            &[
                &worker_id,
                &incarnation,
                &projects_json,
                &profiles_json,
                &policy_digest,
            ],
        )
    }

    /// Claims a task from the server.
    pub fn claim(
        &mut self,
        worker_id: &str,
        incarnation: Uuid,
        allowed_profiles: &[String],
    ) -> Result<Option<Claim>, AdapterError> {
        let profiles: Vec<&str> = allowed_profiles.iter().map(String::as_str).collect();
        let kernel_enabled = self.session.is_kernel_dual_write();
        let owner = self.session.config().owner.clone();
        // Admission and all effect-free contract reads/validation commit
        // together. A malformed future lease cannot leave an orphan attempt.
        self.session.in_tx(|tx| {
            let payload = tx.call_json(
                "SELECT forge_coding_worker_api.claim($1, $2, $3)",
                &[&worker_id, &incarnation, &profiles],
            )?;
            let decoded = payload
                .map(|payload| decode_claim(tx, payload))
                .transpose()?;
            if let Some(claim) = &decoded {
                crate::dao::kernel_dual_write::on_worker_claim(tx, kernel_enabled, &owner, claim)?;
                tx.reserve_workspace(&owner, claim)?;
            }
            Ok(decoded)
        })
    }

    /// Claims precisely the task addressed by a persisted dispatch event.
    /// Admission and decoding share the transaction that installs the lease.
    pub fn claim_dispatch(
        &mut self,
        worker_id: &str,
        incarnation: Uuid,
        allowed_profiles: &[String],
        request: ClaimTask,
    ) -> Result<ClaimDisposition<Lease>, AdapterError> {
        if !allowed_profiles.contains(&request.profile) {
            return Err(AdapterError::Protocol(
                "task notification does not match the selected worker profile".into(),
            ));
        }
        let kernel_enabled = self.session.is_kernel_dual_write();
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            let result = tx
                .call_json(
                    "SELECT forge_coding_worker_api.claim_dispatch($1,$2,$3,$4,$5)",
                    &[
                        &request.event_id,
                        &request.task_id,
                        &request.profile,
                        &worker_id,
                        &incarnation,
                    ],
                )?
                .ok_or_else(|| {
                    AdapterError::Protocol("Missing JetStream claim disposition".into())
                })?;
            match result.get("disposition").and_then(Value::as_str) {
                Some("deferred") => Ok(ClaimDisposition::Deferred),
                Some("resolved") => Ok(ClaimDisposition::Resolved {
                    task_id: request.task_id,
                }),
                Some("acquired") => {
                    let payload = result.get("lease").cloned().ok_or_else(|| {
                        AdapterError::Protocol("Missing JetStream claim lease".into())
                    })?;
                    let claim = decode_claim(tx, payload)?;
                    if claim.task_id != request.task_id.to_string()
                        || claim.agent_profile != request.profile
                        || claim.worker_id != worker_id
                        || claim.incarnation != incarnation
                    {
                        return Err(AdapterError::Protocol(
                            "JetStream claim identity mismatch".into(),
                        ));
                    }
                    crate::dao::kernel_dual_write::on_worker_claim(
                        tx,
                        kernel_enabled,
                        &owner,
                        &claim,
                    )?;
                    tx.reserve_workspace(&owner, &claim)?;
                    Ok(ClaimDisposition::Acquired {
                        task_id: request.task_id,
                        lease: crate::worker_adapter::claim_to_lease(claim),
                    })
                }
                _ => Err(AdapterError::Protocol(
                    "Unknown JetStream claim disposition".into(),
                )),
            }
        })
    }

    /// Renews the lease for the given claim.
    pub fn renew(&mut self, claim: &Claim) -> Result<bool, AdapterError> {
        if !self.session.is_kernel_dual_write() {
            return self.session.call_bool(
                "SELECT forge_coding_worker_api.renew($1, $2)",
                &[&claim.attempt_id, &claim.attempt_token],
            );
        }
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            let ok = tx.call_bool(
                "SELECT forge_coding_worker_api.renew($1, $2)",
                &[&claim.attempt_id, &claim.attempt_token],
            )?;
            if ok {
                let lease_expires_at = crate::dao::kernel_dual_write::read_attempt_lease_expiry_tx(
                    tx,
                    claim.attempt_id,
                    claim.attempt_token,
                )?;
                crate::dao::kernel_dual_write::on_worker_renew(
                    tx,
                    true,
                    &owner,
                    claim,
                    None,
                    lease_expires_at,
                )?;
            }
            Ok(ok)
        })
    }

    /// Returns the renewal status for the given claim.
    pub fn renew_status(
        &mut self,
        claim: &Claim,
        progress_signal: Option<&str>,
    ) -> Result<RenewStatus, AdapterError> {
        let typed = self.session.call_bool(
            "SELECT to_regprocedure($1) IS NOT NULL",
            &[&"forge_coding_worker_api.renew_status(uuid,uuid,text)"],
        )?;
        if !typed {
            return if self.renew(claim)? {
                Ok(RenewStatus::Renewed)
            } else {
                Ok(RenewStatus::LeaseExpired)
            };
        }
        if !self.session.is_kernel_dual_write() {
            let text = self
                .session
                .call_text(
                    "SELECT forge_coding_worker_api.renew_status($1, $2, $3)",
                    &[&claim.attempt_id, &claim.attempt_token, &progress_signal],
                )?
                .ok_or_else(|| {
                    AdapterError::Protocol("renew_status returned no row".to_string())
                })?;
            return RenewStatus::parse(&text);
        }
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            let text = tx
                .call_scalar::<String>(
                    "SELECT forge_coding_worker_api.renew_status($1, $2, $3)",
                    &[&claim.attempt_id, &claim.attempt_token, &progress_signal],
                )?
                .ok_or_else(|| {
                    AdapterError::Protocol("renew_status returned no row".to_string())
                })?;
            let status = RenewStatus::parse(&text)?;
            if status == RenewStatus::Renewed {
                let lease_expires_at = crate::dao::kernel_dual_write::read_attempt_lease_expiry_tx(
                    tx,
                    claim.attempt_id,
                    claim.attempt_token,
                )?;
                crate::dao::kernel_dual_write::on_worker_renew(
                    tx,
                    true,
                    &owner,
                    claim,
                    progress_signal,
                    lease_expires_at,
                )?;
            }
            Ok(status)
        })
    }

    /// Returns the typed renewal-plus-deadline result (None before M47,
    /// where the caller falls back to renew_status).
    pub fn renew_deadline(
        &mut self,
        claim: &Claim,
        progress_signal: Option<&str>,
    ) -> Result<Option<RenewDeadline>, AdapterError> {
        if !self.session.is_kernel_dual_write() {
            let payload = self.session.call_json(
                "SELECT forge_coding_worker_api.renew_deadline($1, $2, $3)",
                &[&claim.attempt_id, &claim.attempt_token, &progress_signal],
            )?;
            return payload.map(RenewDeadline::from_json).transpose();
        }
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            let payload = tx.call_json(
                "SELECT forge_coding_worker_api.renew_deadline($1, $2, $3)",
                &[&claim.attempt_id, &claim.attempt_token, &progress_signal],
            )?;
            let parsed = payload.map(RenewDeadline::from_json).transpose()?;
            if parsed
                .as_ref()
                .is_some_and(|d| d.status == RenewStatus::Renewed)
            {
                let lease_expires_at = crate::dao::kernel_dual_write::read_attempt_lease_expiry_tx(
                    tx,
                    claim.attempt_id,
                    claim.attempt_token,
                )?;
                crate::dao::kernel_dual_write::on_worker_renew(
                    tx,
                    true,
                    &owner,
                    claim,
                    progress_signal,
                    lease_expires_at,
                )?;
            }
            Ok(parsed)
        })
    }

    /// Publishes the outcome of the given claim.
    ///
    /// `usage` stays a JSON document here on purpose: the attempt-usage
    /// DTO is owned by the usage slice (S6) and gets its typed form
    /// there; the manifest and stop proof are exact-key shapes and are
    /// typed now.
    #[expect(
        clippy::too_many_arguments,
        reason = "Preserve the frozen public SQL adapter contract and parameter order"
    )]
    pub fn publish(
        &mut self,
        claim: &Claim,
        outcome: &str,
        manifest: Option<&ResultManifest>,
        usage: Option<Value>,
        summary: &str,
        stop_proof: &StopProof,
        failure_cause: Option<&str>,
    ) -> Result<Option<PublishReceipt>, AdapterError> {
        let manifest_json = manifest.map(ResultManifest::to_json);
        let proof_json = stop_proof.to_json();
        let with_cause_sig = concat!(
            "forge_coding_worker_api.publish_with_cause",
            "(uuid,uuid,text,jsonb,jsonb,text,jsonb,text)"
        );
        if !self.session.is_kernel_dual_write() {
            let payload = if outcome == "failed"
                && failure_cause.is_some()
                && self
                    .session
                    .call_bool("SELECT to_regprocedure($1) IS NOT NULL", &[&with_cause_sig])?
            {
                self.session.call_json(
                    "SELECT forge_coding_worker_api.publish_with_cause(\
                     $1, $2, $3, $4, $5, $6, $7, $8)",
                    &[
                        &claim.attempt_id,
                        &claim.attempt_token,
                        &outcome,
                        &manifest_json,
                        &usage,
                        &summary,
                        &proof_json,
                        &failure_cause,
                    ],
                )?
            } else {
                self.session.call_json(
                    "SELECT forge_coding_worker_api.publish($1, $2, $3, $4, $5, $6, $7)",
                    &[
                        &claim.attempt_id,
                        &claim.attempt_token,
                        &outcome,
                        &manifest_json,
                        &usage,
                        &summary,
                        &proof_json,
                    ],
                )?
            };
            return payload.map(PublishReceipt::from_json).transpose();
        }
        let owner = self.session.config().owner.clone();
        self.session.in_repeatable_read_tx_retrying(|tx| {
            let pre_publish_lease_expires_at =
                crate::dao::kernel_dual_write::try_read_attempt_lease_expiry_tx(
                    tx,
                    claim.attempt_id,
                    claim.attempt_token,
                )?;
            let has_with_cause = outcome == "failed"
                && failure_cause.is_some()
                && tx.call_bool("SELECT to_regprocedure($1) IS NOT NULL", &[&with_cause_sig])?;
            let payload = if has_with_cause {
                tx.call_json(
                    "SELECT forge_coding_worker_api.publish_with_cause(\
                     $1, $2, $3, $4, $5, $6, $7, $8)",
                    &[
                        &claim.attempt_id,
                        &claim.attempt_token,
                        &outcome,
                        &manifest_json,
                        &usage,
                        &summary,
                        &proof_json,
                        &failure_cause,
                    ],
                )?
            } else {
                tx.call_json(
                    "SELECT forge_coding_worker_api.publish($1, $2, $3, $4, $5, $6, $7)",
                    &[
                        &claim.attempt_id,
                        &claim.attempt_token,
                        &outcome,
                        &manifest_json,
                        &usage,
                        &summary,
                        &proof_json,
                    ],
                )?
            };
            let parsed = payload.map(PublishReceipt::from_json).transpose()?;
            if let Some(receipt) = &parsed {
                crate::dao::kernel_dual_write::on_worker_publish(
                    tx,
                    true,
                    &owner,
                    claim,
                    receipt,
                    manifest_json.as_ref(),
                    usage.as_ref(),
                    summary,
                    failure_cause,
                    pre_publish_lease_expires_at,
                )?;
            }
            Ok(parsed)
        })
    }

    /// Queues the independent review of a reconciled implement
    /// result: the review-admission advisory lock and the
    /// queue_review call run in one owner-scoped transaction
    /// (WorkerDB.queue_review). The lock key is the transaction's
    /// own forge.coding_owner setting, which is exactly the owner
    /// the Python facade passes explicitly.
    pub fn queue_review(
        &mut self,
        claim: &Claim,
        receipt_id: Uuid,
    ) -> Result<Option<String>, AdapterError> {
        const REVIEW_ADMISSION_LOCK_SALT: i64 = 731492647451;
        let kernel_enabled = self.session.is_kernel_dual_write();
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            tx.call_void(
                "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended(current_setting('forge.coding_owner'), $1))",
                &[&REVIEW_ADMISSION_LOCK_SALT],
            )?;
            let value = tx.call_json(
                "SELECT to_jsonb(forge_coding_worker_api.queue_review($1, $2, $3))",
                &[&claim.attempt_id, &claim.attempt_token, &receipt_id],
            )?;
            let review_id = value.and_then(|v| v.as_str().map(str::to_string));
            if let Some(rev) = &review_id {
                crate::dao::kernel_dual_write::on_worker_queue_review(
                    tx,
                    kernel_enabled,
                    &owner,
                    claim,
                    rev,
                )?;
            }
            Ok(review_id)
        })
    }

    /// Records the stop of the given claim.
    pub fn record_stop(
        &mut self,
        claim: &Claim,
        stop_proof: &StopProof,
        summary: &str,
        cause: &str,
    ) -> Result<(), AdapterError> {
        let proof_json = stop_proof.to_json();
        if !self.session.is_kernel_dual_write() {
            return self.session.call_void(
                "SELECT forge_coding_worker_api.record_stop($1, $2, $3, $4, $5)",
                &[
                    &claim.attempt_id,
                    &claim.attempt_token,
                    &proof_json,
                    &summary,
                    &cause,
                ],
            );
        }
        let owner = self.session.config().owner.clone();
        self.session.in_tx(|tx| {
            tx.call_void(
                "SELECT forge_coding_worker_api.record_stop($1, $2, $3, $4, $5)",
                &[
                    &claim.attempt_id,
                    &claim.attempt_token,
                    &proof_json,
                    &summary,
                    &cause,
                ],
            )?;
            crate::dao::kernel_dual_write::on_worker_stop(tx, true, &owner, claim, summary, cause)
        })
    }

    /// Checks if cancellation is requested for the given claim.
    pub fn cancellation_requested(&mut self, claim: &Claim) -> Result<bool, AdapterError> {
        self.session.call_bool(
            "SELECT forge_coding_worker_api.cancellation_requested($1, $2)",
            &[&claim.attempt_id, &claim.attempt_token],
        )
    }

    /// Records a checkpoint summary for the given claim
    /// (forge_coding_worker_api.checkpoint).
    pub fn checkpoint(&mut self, claim: &Claim, summary: &str) -> Result<(), AdapterError> {
        if !self.session.is_kernel_dual_write() {
            return self.session.call_void(
                "SELECT forge_coding_worker_api.checkpoint($1, $2, $3)",
                &[&claim.attempt_id, &claim.attempt_token, &summary],
            );
        }
        let owner = self.session.config().owner.clone();
        let idem = format!("ckpt:{}", uuid::Uuid::new_v4());
        self.session.in_tx(|tx| {
            tx.call_void(
                "SELECT forge_coding_worker_api.checkpoint($1, $2, $3)",
                &[&claim.attempt_id, &claim.attempt_token, &summary],
            )?;
            crate::dao::kernel_dual_write::on_worker_checkpoint(
                tx, true, &owner, claim, 0, summary, &idem,
            )
        })
    }

    /// Appends one result chunk for the given claim
    /// (forge_coding_worker_api.append_result; index 0..1024, content
    /// 1..=16384 UTF-8 bytes - bounds enforced server-side and by the
    /// worker crate's spool).
    pub fn append_result(
        &mut self,
        claim: &Claim,
        index: i32,
        content: &str,
    ) -> Result<(), AdapterError> {
        self.session.call_void(
            "SELECT forge_coding_worker_api.append_result($1, $2, $3, $4)",
            &[&claim.attempt_id, &claim.attempt_token, &index, &content],
        )
    }

    /// Reports progress for the given claim.
    pub fn report_progress(
        &mut self,
        claim: &Claim,
        sequence: i32,
        kind: &str,
        summary: &str,
    ) -> Result<(), AdapterError> {
        if !self.session.is_kernel_dual_write() {
            return self.session.call_void(
                "SELECT forge_coding_worker_api.report_progress($1, $2, $3, $4, $5)",
                &[
                    &claim.attempt_id,
                    &claim.attempt_token,
                    &sequence,
                    &kind,
                    &summary,
                ],
            );
        }
        let owner = self.session.config().owner.clone();
        let step = u32::try_from(sequence.max(0)).unwrap_or(0);
        let idem = format!("prog:{}:{sequence}", claim.attempt_id);
        self.session.in_tx(|tx| {
            tx.call_void(
                "SELECT forge_coding_worker_api.report_progress($1, $2, $3, $4, $5)",
                &[
                    &claim.attempt_id,
                    &claim.attempt_token,
                    &sequence,
                    &kind,
                    &summary,
                ],
            )?;
            crate::dao::kernel_dual_write::on_worker_checkpoint(
                tx, true, &owner, claim, step, summary, &idem,
            )
        })
    }

    /// Shared claim-scoped JSON call for the context reads
    /// (worker_context.rs): every read authenticates with the
    /// attempt (id, token) pair and returns one jsonb value.
    pub(crate) fn call_json_for_claim(
        &mut self,
        select: &str,
        claim: &Claim,
    ) -> Result<Option<Value>, AdapterError> {
        self.session
            .call_json(select, &[&claim.attempt_id, &claim.attempt_token])
    }

    /// Shared no-argument JSON call for the context reads.
    pub(crate) fn call_json_no_args(
        &mut self,
        select: &str,
    ) -> Result<Option<Value>, AdapterError> {
        self.session.call_json(select, &[])
    }
}

#[cfg(test)]
#[path = "tests/worker.rs"]
mod tests;
