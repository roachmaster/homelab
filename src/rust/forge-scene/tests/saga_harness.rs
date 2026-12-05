//! The shared in-memory saga harness: one JSON-row store
//! behind a WorkflowTx, so the real WorkflowStore,
//! WorkflowCoordinator, and owner/recovery services drive the
//! same state the assertions read. Methods a bound scenario
//! does not exercise stay unimplemented, exactly like the
//! in-crate scripted doubles; promote them to live row ops as
//! scenarios grow into them.

// Shared across 15+ integration test binaries (`#[path = "saga_harness.rs"]`),
// each of which exercises only a subset of its helpers.
#![allow(dead_code)]

#[path = "saga_harness/handoff.rs"]
mod handoff;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use forge_work::external_tx::{ExternalTx, ExternalTxFactory, LockMode};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::retry_events::{RetryEvents, RetryScope};
use forge_work::work_actors::Actor;
use forge_work::work_error::WorkError;
use forge_work::work_requests::{ResumeRequest, SubmitRequest};
use forge_work::work_types::{ControlOutcome, TaskSummary};
use forge_work::workflow_tx::{WorkflowTx, WorkflowTxFactory};
use serde_json::{json, Value};
use uuid::Uuid;

/// The whole in-memory Forge database for one scenario world:
/// JSON rows keyed by id, plus the ordered event stream.
#[derive(Default, Clone)]
pub struct SagaDb {
    pub workflows: BTreeMap<String, Value>,
    pub tasks: BTreeMap<String, Value>,
    pub actions: BTreeMap<String, Value>,
    pub attempts: BTreeMap<String, Value>,
    pub reviews: BTreeMap<String, Value>,
    pub workflow_reviews: BTreeMap<String, Value>,
    pub plan_decisions: BTreeMap<String, Value>,
    pub receipts: BTreeMap<String, Value>,
    pub feedback: BTreeMap<String, Value>,
    pub owner_capability: Option<Value>,
    pub superseding_schema: bool,
    pub handoff_schema: bool,
    pub denied_workflow_roles: Vec<(Uuid, String, String)>,
    pub workflow_tx_owner: Option<String>,
    pub job_notifications: usize,
    pub publications: BTreeMap<String, Value>,
    pub events: Vec<Value>,
    pub retry_events: BTreeMap<String, Value>,
    pub readiness: Vec<Value>,
    pub peer_verdict_scan: Vec<Value>,
    pub assignments: BTreeMap<String, Value>,
    pub workflow_tasks: Vec<Value>,
    pub ext_artifacts: BTreeMap<String, Value>,
    pub external_save_failure: bool,
    pub control_receipts: BTreeMap<String, Value>,
    pub budgets: BTreeMap<String, Value>,
    pub plan_overrides: BTreeMap<String, Value>,
    pub scope_disabled: Vec<String>,
    pub main_head: Option<String>,
    pub attempt_result_chunks: BTreeMap<Uuid, Vec<Value>>,
    pub clock: i128,
    seq: u64,
}

impl SagaDb {
    pub fn next_scope(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Monotonic ISO-8601 timestamp for harness-written events and updates.
    pub fn now_iso(&mut self) -> String {
        self.clock += 1;
        let total_secs = self.clock.max(0) as u64;
        let minutes = (total_secs / 60) % 60;
        let seconds = total_secs % 60;
        let hours = 2 + (total_secs / 3600) % 21;
        format!("2026-11-27T{hours:02}:{minutes:02}:{seconds:02}+00:00")
    }

    /// The ordered event kinds recorded for one task.
    pub fn event_kinds(&self, task_id: Uuid) -> Vec<String> {
        self.events
            .iter()
            .filter(|e| e["task_id"] == json!(task_id.to_string()))
            .map(|e| e["kind"].as_str().unwrap_or("").to_string())
            .collect()
    }

    /// The ordered event rows recorded for one task.
    pub fn task_events(&self, task_id: Uuid) -> Vec<Value> {
        let key = task_id.to_string();
        self.events
            .iter()
            .filter(|e| e["task_id"] == json!(key))
            .cloned()
            .collect()
    }
}

/// Mirror `forge-postgres::work_rows::insert_event` + `workflow_adapter::insert_event`,
/// writing both the merged `payload` (`actor`, `cause`, `cause_detail`) and top-level
/// `actor_kind`, `actor_id`, `occurred_at`, `sequence`, and `event_id` fields so all
/// event guards (`operator_cancelled`, `blocked_event`) fire on harness-written rows.
#[allow(clippy::too_many_arguments)]
pub fn record_event(
    db: &mut SagaDb,
    project: &str,
    task_id: Uuid,
    kind: &str,
    payload: Value,
    actor: &Actor,
    cause: Option<&str>,
    cause_detail: Option<&str>,
    first: bool,
) -> Uuid {
    let task_id_str = task_id.to_string();
    let sequence = if first {
        1
    } else {
        db.events
            .iter()
            .filter(|e| text(e, "task_id") == task_id_str)
            .filter_map(|e| number(e, "sequence"))
            .max()
            .unwrap_or(0)
            + 1
    };
    let actor_obj = json!({
        "kind": actor.kind.as_str(),
        "id": actor.id,
    });
    let mut merged = payload;
    if let Some(object) = merged.as_object_mut() {
        object.insert("actor".to_string(), actor_obj.clone());
        if let Some(c) = cause {
            object.insert("cause".to_string(), Value::String(c.to_string()));
            if let Some(detail) = cause_detail {
                object.insert(
                    "cause_detail".to_string(),
                    Value::String(detail.to_string()),
                );
            }
        }
    }
    let correlation_id = merged
        .get("correlation_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            db.tasks
                .get(&task_id_str)
                .and_then(|t| t.get("correlation_id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let event_id = Uuid::new_v4();
    let occurred_at = db.now_iso();
    db.events.push(json!({
        "id": event_id.to_string(),
        "event_id": event_id.to_string(),
        "project": project,
        "project_alias": project,
        "task_id": task_id_str,
        "correlation_id": correlation_id,
        "sequence": sequence,
        "kind": kind,
        "event_kind": kind,
        "payload": merged,
        "actor": actor_obj,
        "actor_kind": actor.kind.as_str(),
        "actor_id": actor.id,
        "cause": cause,
        "cause_detail": cause_detail,
        "occurred_at": occurred_at,
        "first": first,
    }));
    event_id
}

fn push_savepoint(savepoints: &mut Vec<(String, SagaDb)>, db: &SharedDb, name: &str) {
    savepoints.push((name.to_string(), lock_db(db).clone()));
}

fn rollback_savepoint(
    savepoints: &mut Vec<(String, SagaDb)>,
    db: &SharedDb,
    name: &str,
) -> Result<(), WorkError> {
    let Some(idx) = savepoints.iter().rposition(|(n, _)| n == name) else {
        return Err(WorkError::store(format!("unknown savepoint: {name}")));
    };
    savepoints.truncate(idx + 1);
    *lock_db(db) = savepoints[idx].1.clone();
    Ok(())
}

fn release_savepoint(savepoints: &mut Vec<(String, SagaDb)>, name: &str) -> Result<(), WorkError> {
    let Some(idx) = savepoints.iter().rposition(|(n, _)| n == name) else {
        return Err(WorkError::store(format!("unknown savepoint: {name}")));
    };
    savepoints.truncate(idx);
    Ok(())
}

/// Mirror `forge-postgres::work_admission_resume::resume` observable effects:
/// check expected_revision, update the task row (`status = "queued"`, `revision += 1`,
/// `agent_profile`, `pinned_recipe`, `recipe_digest`, clear `cancelled_at`, set `updated_at`),
/// append a `"resumed"` event via `record_event`, and store a `"resume"` control receipt.
pub fn apply_resume_transition(
    db: &mut SagaDb,
    request: &ResumeRequest,
    recipe: &PinnedRecipe,
) -> Result<Value, WorkError> {
    let task_key = request.task_id.to_string();
    let current_rev = db
        .tasks
        .get(&task_key)
        .and_then(|row| number(row, "revision"));
    if let Some(rev) = current_rev {
        if rev != request.expected_revision {
            return Err(WorkError::rejected(409, "revision_conflict"));
        }
    }
    let new_revision = request.expected_revision + 1;
    let now = db.now_iso();
    let recipe_doc = json!({
        "version": recipe.version,
        "backend": recipe.backend,
        "model": recipe.model,
        "resource_profile": recipe.resource_profile,
        "mode": recipe.mode,
        "generation_token_limit": Value::Null,
        "policy_digest": recipe.policy_digest,
    });
    if let Some(row) = db.tasks.get_mut(&task_key) {
        row["status"] = json!("queued");
        row["revision"] = json!(new_revision);
        row["agent_profile"] = json!(request.agent_profile);
        row["pinned_recipe"] = recipe_doc;
        row["recipe_digest"] = json!(request.recipe_digest);
        row["cancelled_at"] = Value::Null;
        row["updated_at"] = json!(now);
    }
    let mut event_payload = json!({
        "base_revision": request.expected_revision,
        "revision": new_revision,
        "agent_profile": request.agent_profile,
        "recipe_digest": request.recipe_digest,
        "reconciliation_receipt_id": request.reconciliation_receipt_id.to_string(),
    });
    if !request.note.is_empty() {
        event_payload["note"] = Value::String(request.note.clone());
    }
    record_event(
        db,
        &request.project_alias,
        request.task_id,
        "resumed",
        event_payload,
        &request.actor,
        None,
        None,
        false,
    );
    let receipt_json = json!({
        "project_alias": request.project_alias,
        "task_id": task_key,
        "base_revision": request.expected_revision,
        "revision": new_revision,
        "status": "queued",
        "recipe_digest": request.recipe_digest,
    });
    db.control_receipts.insert(
        format!(
            "{}:{}:{}",
            request.project_alias, request.task_id, request.idempotency_key
        ),
        json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "action": "resume",
            "idempotency_key": request.idempotency_key,
            "intent_digest": request.recipe_digest,
            "base_revision": request.expected_revision,
            "result_revision": new_revision,
            "receipt_json": receipt_json,
        }),
    );
    Ok(json!({"status": "resumed", "task_id": request.task_id.to_string()}))
}

fn apply_recorded_resume_transition(
    db: &mut SagaDb,
    request: &ResumeRequest,
    recipe: &PinnedRecipe,
) -> Result<Value, WorkError> {
    let workspace = db
        .receipts
        .get(&request.reconciliation_receipt_id.to_string())
        .map(|row| row["workspace_digest"].clone())
        .ok_or_else(|| WorkError::rejected(409, "reconcile_required"))?;
    apply_resume_transition(db, request, recipe)?;
    let task = db.tasks.get_mut(&request.task_id.to_string()).unwrap();
    task["pinned_recipe"] = recipe.to_dict();
    task["resume_workspace_digest"] = workspace.clone();
    task["legacy_resume_note"] = json!(request.note);
    task["review_required"] = json!(task["mode"] == "implement");
    db.events.last_mut().unwrap()["payload"]["workspace_digest"] = workspace;
    let control = db
        .control_receipts
        .get_mut(&format!(
            "{}:{}:{}",
            request.project_alias, request.task_id, request.idempotency_key
        ))
        .unwrap();
    control["intent_digest"] = json!(forge_work::control_replay::resume(request).intent_digest);
    let receipt = control["receipt_json"].clone();
    db.job_notifications += 1;
    Ok(receipt)
}

fn feedback_retry_actions(db: &SagaDb, workflow_id: Uuid) -> impl Iterator<Item = &Value> {
    db.actions.values().filter(move |row| {
        uuid_of(row, "workflow_id") == Some(workflow_id)
            && text(row, "kind") == "decide"
            && ["feedback-delivery-retry:", "peer-feedback-delivery-retry:"]
                .iter()
                .any(|prefix| text(row, "source_key").starts_with(prefix))
    })
}

fn feedback_backoff_cutoff(db: &SagaDb) -> String {
    let seconds = (7200 + db.clock - 60).max(0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("2026-11-27T{hours:02}:{minutes:02}:{seconds:02}+00:00")
}

/// Mirror `forge-postgres::work_admission_submit::submit` over `SagaDb` with
/// transactional rollback on error: checks current `main_head` (or latest completed
/// merge commit in `db.actions`) against `request.base_revision` and rejects stale
/// base revisions with `409 result_mismatch` before writing any task or event.
pub fn submit_task(db: &mut SagaDb, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
    let snapshot = db.clone();
    let result = (|| -> Result<ControlOutcome, WorkError> {
        let live_head = db.main_head.clone().or_else(|| {
            db.actions
                .values()
                .filter(|a| {
                    text(a, "project_alias") == request.project_alias
                        && text(a, "kind") == "merge"
                        && text(a, "status") == "completed"
                        && a["finish_receipt"]["status"].as_str() == Some("merged")
                })
                .filter_map(|a| a["finish_receipt"]["receipt"]["merge_commit"].as_str())
                .map(str::to_string)
                .next_back()
        });
        if let Some(head) = live_head {
            if head != request.base_revision {
                return Err(WorkError::rejected(409, "result_mismatch"));
            }
        }
        let task_id = Uuid::new_v4();
        let correlation_id = Uuid::new_v4();
        let created_at = db.now_iso();
        let workflow_id = request.workflow_snapshot.as_ref().map(|_| Uuid::new_v4());
        if let (Some(wf_id), Some(wf_snap)) = (workflow_id, &request.workflow_snapshot) {
            let digest = wf_snap["policy_digest"]
                .as_str()
                .or(request.workflow_policy_digest.as_deref())
                .unwrap_or_default();
            db.workflows.insert(
                wf_id.to_string(),
                json!({
                    "workflow_id": wf_id.to_string(),
                    "project_alias": request.project_alias,
                    "root_task_id": task_id.to_string(),
                    "policy_digest": digest,
                    "snapshot": wf_snap,
                    "phase": "active",
                }),
            );
        }
        let pinned_recipe = request
            .workflow_snapshot
            .as_ref()
            .and_then(|snap| snap.get("recipes"))
            .and_then(Value::as_object)
            .and_then(|recipes| {
                recipes.values().find_map(|entry| {
                    if entry.get("digest").and_then(Value::as_str)
                        == Some(request.recipe_digest.as_str())
                    {
                        entry.get("recipe").cloned()
                    } else {
                        None
                    }
                })
            });
        db.tasks.insert(
            task_id.to_string(),
            json!({
                "id": task_id.to_string(),
                "task_id": task_id.to_string(),
                "correlation_id": correlation_id.to_string(),
                "project_alias": request.project_alias,
                "workflow_id": workflow_id.map(|w| w.to_string()),
                "base_revision": request.base_revision,
                "mode": request.mode,
                "agent_profile": request.agent_profile,
                "recipe_digest": request.recipe_digest,
                "pinned_recipe": pinned_recipe,
                "prompt": request.prompt,
                "acceptance_criteria": request.acceptance_criteria,
                "task_kind": request.task_kind,
                "defect": request.defect,
                "status": "queued",
                "revision": 1,
                "created_at": created_at,
                "updated_at": created_at,
            }),
        );
        let event_id = record_event(
            db,
            &request.project_alias,
            task_id,
            "queued",
            json!({
                "correlation_id": correlation_id.to_string(),
                "base_revision": request.base_revision,
                "mode": request.mode,
                "agent_profile": request.agent_profile,
                "recipe_digest": request.recipe_digest,
                "revision": 1,
            }),
            &request.actor,
            None,
            None,
            true,
        );
        Ok(ControlOutcome {
            receipt_id: event_id,
            task: TaskSummary {
                task_id,
                correlation_id,
                project_alias: request.project_alias.clone(),
                base_revision: request.base_revision.clone(),
                mode: request.mode.clone(),
                agent_profile: request.agent_profile.clone(),
                recipe_digest: request.recipe_digest.clone(),
                status: "queued".to_string(),
                revision: 1,
                created_at: created_at.clone(),
                title: Some(request.prompt.lines().next().unwrap_or("").to_string()),
                task_kind: request.task_kind.clone(),
                defect: request.defect.clone(),
                filed_defects: Vec::new(),
                workflow_required: Some(workflow_id.is_some()),
                workflow_phase: workflow_id.map(|_| "active".to_string()),
                updated_at: Some(created_at),
                workflow_enabled: Some(true),
                delivery: None,
                retry_event: None,
            },
            replayed: false,
            recorded_receipt: None,
        })
    })();
    if result.is_err() {
        *db = snapshot;
    }
    result
}

/// Apply a set document to a row, interpreting the SQL
/// port's {"$incr": n} and {"$now": true} directives.
fn apply_set(row: &mut Value, set: &Value) {
    if let (Some(dst), Some(src)) = (row.as_object_mut(), set.as_object()) {
        for (key, value) in src {
            if let Some(incr) = value.get("$incr").and_then(Value::as_i64) {
                let current = dst.get(key).and_then(Value::as_i64).unwrap_or(0);
                dst.insert(key.clone(), json!(current + incr));
            } else if value.get("$now").and_then(Value::as_bool) == Some(true) {
                dst.insert(key.clone(), json!("2026-11-27T02:00:00+00:00"));
            } else {
                dst.insert(key.clone(), value.clone());
            }
        }
    }
}

pub type SharedDb = Arc<Mutex<SagaDb>>;

pub fn shared_db() -> SharedDb {
    Arc::new(Mutex::new(SagaDb::default()))
}

pub fn lock_db(db: &SharedDb) -> MutexGuard<'_, SagaDb> {
    db.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(row: &Value, key: &str) -> Option<i64> {
    row.get(key).and_then(Value::as_i64)
}

fn uuid_of(row: &Value, key: &str) -> Option<Uuid> {
    row.get(key)
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse().ok())
}

/// One transaction over the shared store. Each factory run
/// hands the service body a fresh SagaTx on the same SagaDb,
/// mirroring how every SQL transaction sees one database.
pub struct SagaTx {
    pub db: SharedDb,
    scope: u64,
    owner: String,
    savepoints: Vec<(String, SagaDb)>,
}

impl SagaTx {
    pub fn new(db: SharedDb, scope: u64) -> Self {
        let owner = lock_db(&db)
            .workflow_tx_owner
            .clone()
            .unwrap_or_else(|| "saga-harness".to_string());
        SagaTx {
            db,
            scope,
            owner,
            savepoints: Vec::new(),
        }
    }
    fn insert_verification_retry(
        &mut self,
        request: &forge_work::decision_requests::ReviewDecideRequest,
        task: &Value,
        review: &Value,
    ) -> Result<Value, WorkError> {
        let prior_retries = number(review, "infrastructure_retries").unwrap_or(0);
        let revision = request.expected_revision + 1;
        let id = Uuid::new_v4();
        {
            let mut db = lock_db(&self.db);
            let next_review_no = db
                .reviews
                .values()
                .filter(|row| {
                    row["task_id"] == task["id"]
                        && row["project_alias"] == task["project_alias"]
                        && row["owner_id"] == task["owner_id"]
                })
                .filter_map(|row| number(row, "review_no"))
                .max()
                .unwrap_or(0)
                + 1;
            let mut row = json!({
                "review_id": id.to_string(),
                "previous_review_id": request.review_id.to_string(),
                "source_revision": revision,
                "review_no": next_review_no,
                "infrastructure_retries": prior_retries + 1,
                "status": "pending",
                "summary": request.note,
            });
            for column in [
                "owner_id",
                "project_alias",
                "task_id",
                "attempt_id",
                "plan_decision_id",
                "scope_plan_decision_id",
                "reconciliation_receipt_id",
                "base_revision",
                "workspace_digest",
                "parent_result_sha256",
                "round",
                "stagnant_rounds",
                "candidate_commit",
                "phase",
                "owner_decision",
                "verification",
                "target_publication_id",
                "source_publication_id",
                "gate_manifest_sha256",
            ] {
                row[column] = review[column].clone();
            }
            db.reviews.insert(id.to_string(), row);
            let updated_at = db.now_iso();
            apply_set(
                db.tasks.get_mut(&request.task_id.to_string()).unwrap(),
                &json!({
                    "revision": revision, "updated_at": updated_at,
                }),
            );
        }
        let receipt = json!({
            "project_alias": request.project_alias, "task_id": request.task_id.to_string(),
            "base_revision": request.expected_revision, "revision": revision,
            "status": task["status"], "review_id": id.to_string(),
        });
        let intent = forge_work::owner_reverification::request_digest(&json!({
            "project_alias": request.project_alias, "task_id": request.task_id.to_string(),
            "expected_revision": request.expected_revision, "review_id": request.review_id.to_string(),
            "decision": request.decision.as_str(), "agent_profile": request.agent_profile,
            "note": request.note, "findings": request.findings,
            "verified_finding_ids": request.verified_finding_ids,
        }));
        self.insert_control_receipt(
            &request.project_alias,
            request.task_id,
            "review_decide",
            &request.idempotency_key,
            &intent,
            request.expected_revision,
            revision,
            &receipt,
        )?;
        self.insert_event(
            &request.project_alias,
            request.task_id,
            "checkpoint",
            receipt.clone(),
            &request.actor,
            None,
            None,
            false,
        )?;
        self.notify_jobs()?;
        Ok(receipt)
    }
}

impl RetryEvents for SagaTx {
    fn observe_failure(
        &mut self,
        scope: &RetryScope,
        kind: &str,
        source_id: &str,
        digest: &str,
        _passed_kinds: &[String],
        phase_id: &str,
        _passed_phase_ids: &[String],
    ) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(row) = db.retry_events.values_mut().find(|row| {
            text(row, "owner_id") == scope.owner_id
                && text(row, "project_alias") == scope.project_alias
                && text(row, "scope_kind") == scope.scope_kind
                && text(row, "scope_id") == scope.scope_id.to_string()
                && text(row, "kind") == kind
                && text(row, "source_id") == source_id
                && matches!(text(row, "status"), "open" | "reserved")
        }) {
            row["digest"] = json!(digest);
            row["phase_id"] = json!(phase_id);
            return Ok(row.clone());
        }
        let event_id = Uuid::new_v4();
        let row = json!({
            "id": event_id.to_string(),
            "event_id": event_id.to_string(),
            "owner_id": scope.owner_id,
            "project_alias": scope.project_alias,
            "scope_kind": scope.scope_kind,
            "scope_id": scope.scope_id.to_string(),
            "kind": kind,
            "source_id": source_id,
            "digest": digest,
            "phase_id": phase_id,
            "used": 0,
            "limit": 20,
            "status": "open",
        });
        db.retry_events.insert(event_id.to_string(), row.clone());
        Ok(row)
    }

    fn reserve(&mut self, event_id: Uuid, action_key: &str) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let row = db
            .retry_events
            .get_mut(&event_id.to_string())
            .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
        if number(row, "limit").is_some_and(|limit| number(row, "used").unwrap_or(0) >= limit) {
            row["status"] = json!("exhausted");
            return Ok(row.clone());
        }
        row["action_key"] = json!(action_key);
        row["used"] = json!(number(row, "used").unwrap_or(0) + 1);
        Ok(row.clone())
    }

    fn resolve_verified(
        &mut self,
        scope: &RetryScope,
        kind: &str,
        source_id: &str,
        _digest: &str,
        phase_id: Option<&str>,
    ) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let key = db
            .retry_events
            .iter()
            .find(|(_, row)| {
                text(row, "owner_id") == scope.owner_id
                    && text(row, "project_alias") == scope.project_alias
                    && text(row, "scope_kind") == scope.scope_kind
                    && text(row, "scope_id") == scope.scope_id.to_string()
                    && text(row, "kind") == kind
                    && match phase_id {
                        Some(phase) => text(row, "phase_id") == phase,
                        None => text(row, "source_id") == source_id,
                    }
                    && matches!(text(row, "status"), "open" | "reserved" | "exhausted")
            })
            .map(|(key, _)| key.clone())
            .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
        let row = db.retry_events.get_mut(&key).expect("key found");
        row["status"] = json!("resolved");
        Ok(row.clone())
    }

    fn resolve_open_scope(&mut self, scope: &RetryScope) -> Result<i64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut count = 0_i64;
        for row in db.retry_events.values_mut() {
            if text(row, "owner_id") == scope.owner_id
                && text(row, "project_alias") == scope.project_alias
                && text(row, "scope_kind") == scope.scope_kind
                && text(row, "scope_id") == scope.scope_id.to_string()
                && matches!(text(row, "status"), "open" | "reserved")
            {
                row["status"] = json!("resolved");
                count += 1;
            }
        }
        Ok(count)
    }

    fn adopt_legacy(
        &mut self,
        event_id: Uuid,
        used: i64,
        source_id: &str,
        digest: &str,
    ) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let row = db
            .retry_events
            .get_mut(&event_id.to_string())
            .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
        row["used"] = json!(used);
        row["source_id"] = json!(source_id);
        row["digest"] = json!(digest);
        Ok(row.clone())
    }

    fn bind_review(
        &mut self,
        review_id: Uuid,
        event_id: Uuid,
        action_key: &str,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(row) = db.retry_events.get_mut(&event_id.to_string()) {
            row["review_id"] = json!(review_id.to_string());
            row["action_key"] = json!(action_key);
        }
        Ok(())
    }

    fn get(&mut self, event_id: Uuid) -> Result<Value, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.retry_events
            .get(&event_id.to_string())
            .cloned()
            .ok_or_else(|| WorkError::rejected(404, "not_found"))
    }

    fn project(&mut self, scope: &RetryScope) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .retry_events
            .values()
            .find(|row| {
                text(row, "owner_id") == scope.owner_id
                    && text(row, "project_alias") == scope.project_alias
                    && text(row, "scope_kind") == scope.scope_kind
                    && text(row, "scope_id") == scope.scope_id.to_string()
                    && matches!(text(row, "status"), "open" | "reserved")
            })
            .cloned())
    }
}

fn matches_source(row: &Value, pattern: &str) -> bool {
    let key = text(row, "source_key");
    match pattern.strip_suffix('%') {
        Some(prefix) => key.starts_with(prefix),
        None => key == pattern,
    }
}

fn workflow_decide_rows(db: &SagaDb, workflow_id: Uuid) -> impl Iterator<Item = &Value> {
    let workflow = db.workflows.get(&workflow_id.to_string());
    db.actions.values().filter(move |row| {
        uuid_of(row, "workflow_id") == Some(workflow_id)
            && text(row, "kind") == "decide"
            && workflow.is_some_and(|workflow| row["owner_id"] == workflow["owner_id"])
    })
}

impl WorkflowTx for SagaTx {
    fn transition(
        &mut self,
        operation: forge_work::workflow_transition::WorkflowTransition<'_>,
    ) -> Result<Value, WorkError> {
        match operation {
            forge_work::workflow_transition::WorkflowTransition::Handoff {
                command,
                target_profile,
                recipe,
                workspace_digest,
                authority,
            } => self.transfer_task(command, target_profile, recipe, workspace_digest, authority),
            forge_work::workflow_transition::WorkflowTransition::ResumeProviderModel {
                request,
                authority,
                recipe,
            } => {
                let task = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.tasks
                        .get(&request.task_id.to_string())
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                authority.validate(&task, "provider_model_route")?;
                if recipe.digest != request.recipe_digest {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                apply_resume_transition(&mut db, request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::ResumeBinaryPin {
                request,
                authority,
                recipe,
            } => {
                let task = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.tasks
                        .get(&request.task_id.to_string())
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                authority.validate(&task, "stopped_binary_pin")?;
                if recipe.digest != request.recipe_digest {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                apply_resume_transition(&mut db, request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::ResumePlanDirection {
                request,
                authority,
                recipe,
            } => {
                let task = self
                    .task_in_project(&request.project_alias, request.task_id, true)?
                    .filter(|task| task["owner_id"] == self.owner)
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate(&task, "plan_direction")?;
                apply_recorded_resume_transition(&mut lock_db(&self.db), request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::ResumeUnstarted {
                request,
                authority,
                recipe,
            } => {
                let task = self
                    .task_in_project(&request.project_alias, request.task_id, true)?
                    .filter(|task| task["owner_id"] == self.owner)
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate(&task, "native_startup")?;
                apply_recorded_resume_transition(&mut lock_db(&self.db), request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::ResumeCorrected {
                request,
                authority,
                recipe,
            } => {
                let mut db = lock_db(&self.db);
                let task = db
                    .tasks
                    .get(&request.task_id.to_string())
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate(task, "reviewer_correction")?;
                let workflow = db.workflows.get(&authority.workflow_id.to_string());
                let review = db.workflow_reviews.get(&authority.peer_id.to_string());
                if !workflow.is_some_and(|row| {
                    row["enabled"] == true
                        && row["phase"] == "code_review"
                        && row["project_alias"] == request.project_alias
                        && row["owner_id"] == task["owner_id"]
                }) || !review.is_some_and(|row| {
                    row["status"] == "reviewing"
                        && row["target_sha256"] == authority.target_sha256
                        && uuid_of(row, "reviewer_task_id") == Some(request.task_id)
                }) || recipe.digest != request.recipe_digest
                {
                    return Err(WorkError::rejected(403, "denied"));
                }
                apply_recorded_resume_transition(&mut db, request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::ResumeNativeRetry {
                request,
                authority,
                recipe,
            } => {
                let task = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.tasks
                        .get(&request.task_id.to_string())
                        .cloned()
                        .unwrap_or_else(|| json!({}))
                };
                authority.validate(&task, "native_timeout")?;
                if recipe.digest != request.recipe_digest {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                apply_recorded_resume_transition(&mut db, request, recipe)
            }
            forge_work::workflow_transition::WorkflowTransition::Plan {
                request,
                recipe,
                authority,
            } => {
                // Mirror of the SQL plan_decide's observable
                // contract: the bound authority validates, a
                // stale revision conflicts before any mutation,
                // the decision is recorded, the decided task
                // completes, and the follow-up task queues in
                // the same lineage.
                let task = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.tasks
                        .get(&request.task_id.to_string())
                        .cloned()
                        .ok_or_else(|| WorkError::rejected(404, "not_found"))?
                };
                authority.validate(self, &task, "plan")?;
                if number(&task, "revision") != Some(request.expected_revision) {
                    return Err(WorkError::rejected(409, "revision_conflict"));
                }
                if uuid_of(&task, "latest_attempt_id") != Some(request.plan_attempt_id) {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let attempt_sha = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.attempts
                        .values()
                        .find(|row| {
                            text(row, "task_id") == request.task_id.to_string()
                                && (uuid_of(row, "id") == Some(request.plan_attempt_id)
                                    || uuid_of(row, "attempt_id") == Some(request.plan_attempt_id))
                        })
                        .map(|row| text(row, "result_sha256").to_string())
                };
                if attempt_sha.as_deref() != Some(request.plan_sha256.as_str()) {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                if recipe.digest != request.recipe_digest {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let decision = request.decision.as_str();
                let decision_id = Uuid::new_v4();
                let next_task_id = Uuid::new_v4();
                let revision = request.expected_revision + 1;
                {
                    let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.plan_decisions.insert(
                        decision_id.to_string(),
                        json!({
                            "id": decision_id.to_string(),
                            "decision_id": decision_id.to_string(),
                            "task_id": request.task_id.to_string(),
                            "decision": decision,
                            "plan_attempt_id": request.plan_attempt_id.to_string(),
                            "plan_sha256": request.plan_sha256,
                            "note": request.note,
                        }),
                    );
                    if let Some(row) = db.tasks.get_mut(&request.task_id.to_string()) {
                        row["status"] = json!("completed");
                        row["revision"] = json!(revision);
                    }
                    if decision != "cancel" {
                        let mode = if decision == "resume" {
                            "implement"
                        } else {
                            "plan"
                        };
                        db.tasks.insert(
                            next_task_id.to_string(),
                            json!({
                                "id": next_task_id.to_string(),
                                "workflow_id": task["workflow_id"],
                                "root_task_id": task["root_task_id"],
                                "parent_task_id": request.task_id.to_string(),
                                "project_alias": request.project_alias,
                                "mode": mode,
                                "status": "queued",
                                "revision": 1,
                                "agent_profile": request.agent_profile,
                                "pinned_recipe": recipe.to_dict(),
                                "recipe_digest": recipe.digest,
                                "scope_plan_decision_id": decision_id.to_string(),
                                "prompt": task["prompt"],
                                "acceptance_criteria": task["acceptance_criteria"],
                                "base_revision": task["base_revision"],
                                "created_at": "2026-11-27T02:00:00+00:00",
                                "workflow_required": true,
                            }),
                        );
                    }
                }
                self.insert_event(
                    &request.project_alias,
                    request.task_id,
                    "checkpoint",
                    json!({
                        "stage": "plan_decided",
                        "decision": decision,
                        "plan_decision_id": decision_id.to_string(),
                    }),
                    &request.actor,
                    None,
                    None,
                    false,
                )?;
                if decision != "cancel" {
                    self.insert_event(
                        &request.project_alias,
                        next_task_id,
                        "queued",
                        json!({"project_alias": request.project_alias}),
                        &request.actor,
                        None,
                        None,
                        false,
                    )?;
                }
                Ok(json!({
                    "status": "completed",
                    "task_id": request.task_id.to_string(),
                    "plan_decision_id": decision_id.to_string(),
                    "next_task_id": if decision == "cancel" {
                        Value::Null
                    } else {
                        json!(next_task_id.to_string())
                    },
                    "revision": revision,
                }))
            }
            forge_work::workflow_transition::WorkflowTransition::ReviewPreparation {
                request,
                authority,
            } => {
                let task = self
                    .task_in_project(&request.project_alias, request.task_id, true)?
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate_review_decision(request.decision, request.review_id)?;
                authority.validate(&task, "code")?;
                if number(&task, "revision") != Some(request.expected_revision) {
                    return Err(WorkError::rejected(409, "revision_conflict"));
                }
                let review = self
                    .review_row(request.review_id, true)?
                    .filter(|review| {
                        review["task_id"] == task["id"]
                            && review["project_alias"] == task["project_alias"]
                            && review["owner_id"] == task["owner_id"]
                    })
                    .ok_or_else(|| WorkError::rejected(409, "not_reviewable"))?;
                if review["attempt_id"] != task["latest_attempt_id"]
                    || matches!(
                        text(&review, "status"),
                        "pending" | "checking" | "approved" | "cancelled"
                    )
                {
                    return Err(WorkError::rejected(409, "not_reviewable"));
                }
                let root = uuid_of(&task, "repair_root_task_id").unwrap_or(request.task_id);
                let limit = self
                    .budget(&request.project_alias, root)?
                    .and_then(|budget| budget["policy"]["max_infrastructure_retries"].as_i64());
                let prior_retries = number(&review, "infrastructure_retries").unwrap_or(0);
                if limit.is_some_and(|max| prior_retries >= max) {
                    return Err(WorkError::rejected(409, "not_reviewable"));
                }
                self.insert_verification_retry(request, &task, &review)
            }
            forge_work::workflow_transition::WorkflowTransition::ReviewPostfix {
                request,
                authority,
            } => {
                let task = self
                    .task_in_project(&request.project_alias, request.task_id, true)?
                    .filter(|row| row["owner_id"] == self.owner)
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate_review_decision(request.decision, request.review_id)?;
                let review = self
                    .review_row(request.review_id, true)?
                    .filter(|row| {
                        row["task_id"] == task["id"]
                            && row["project_alias"] == task["project_alias"]
                            && row["owner_id"] == task["owner_id"]
                    })
                    .ok_or_else(|| WorkError::rejected(409, "not_reviewable"))?;
                let max_review_no = self
                    .latest_review(&request.project_alias, request.task_id)?
                    .and_then(|row| number(&row, "review_no"));
                authority.validate_append_rows(&task, &review, max_review_no)?;
                let root = uuid_of(&task, "repair_root_task_id").unwrap_or(request.task_id);
                self.budget(&request.project_alias, root)?
                    .ok_or_else(|| WorkError::rejected(409, "not_reviewable"))?;
                self.insert_verification_retry(request, &task, &review)
            }
            forge_work::workflow_transition::WorkflowTransition::ReviewOwner {
                request,
                authority,
            } => {
                let task = self
                    .task_in_project(&request.project_alias, request.task_id, true)?
                    .ok_or_else(|| WorkError::not_found("task"))?;
                authority.validate_review_decision(request.decision, request.review_id)?;
                authority.validate(&task, "code")?;
                let review = self
                    .review_row(request.review_id, true)?
                    .ok_or_else(|| WorkError::not_found("review"))?;
                let max_review_no = self
                    .latest_review(&request.project_alias, request.task_id)?
                    .and_then(|row| number(&row, "review_no"));
                let attempt = self.attempt(
                    request.task_id,
                    uuid_of(&task, "latest_attempt_id").unwrap_or_default(),
                )?;
                authority.validate_append_rows(&task, &review, max_review_no, attempt.as_ref())?;
                self.insert_verification_retry(request, &task, &review)
            }
            forge_work::workflow_transition::WorkflowTransition::Review {
                request,
                recipe,
                authority,
            } => {
                // Mirror of the SQL review_decide's observable
                // contract: approve completes the source task;
                // repair completes it and queues the repair task
                // in the same lineage, linked from the review.
                let task = {
                    let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    db.tasks
                        .get(&request.task_id.to_string())
                        .cloned()
                        .ok_or_else(|| WorkError::rejected(404, "not_found"))?
                };
                authority.validate(self, &task, "code")?;
                if number(&task, "revision") != Some(request.expected_revision) {
                    return Err(WorkError::rejected(409, "revision_conflict"));
                }
                if recipe.digest != request.recipe_digest.clone().unwrap_or_default() {
                    return Err(WorkError::rejected(409, "result_mismatch"));
                }
                let revision = request.expected_revision + 1;
                let repair_task_id = Uuid::new_v4();
                let is_repair = matches!(
                    request.decision,
                    forge_work::decision_requests::ReviewDecision::Repair
                );
                {
                    let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(row) = db.tasks.get_mut(&request.task_id.to_string()) {
                        row["status"] = json!("completed");
                        row["revision"] = json!(revision);
                    }
                    if let Some(review) = db.reviews.get_mut(&request.review_id.to_string()) {
                        review["status"] = json!(if is_repair {
                            "repair_queued"
                        } else {
                            "approved"
                        });
                        if is_repair {
                            review["repair_task_id"] = json!(repair_task_id.to_string());
                        }
                    }
                    if is_repair {
                        db.tasks.insert(
                            repair_task_id.to_string(),
                            json!({
                                "id": repair_task_id.to_string(),
                                "workflow_id": task["workflow_id"],
                                "root_task_id": task["root_task_id"],
                                "parent_task_id": request.task_id.to_string(),
                                "repair_root_task_id": if task["repair_root_task_id"].is_null() {
                                    task["id"].clone()
                                } else {
                                    task["repair_root_task_id"].clone()
                                },
                                "project_alias": request.project_alias,
                                "mode": "implement",
                                "status": "queued",
                                "revision": 1,
                                "agent_profile": request.agent_profile,
                                "pinned_recipe": recipe.to_dict(),
                                "recipe_digest": recipe.digest,
                                "plan_decision_id": task["plan_decision_id"],
                                "scope_plan_decision_id": task["scope_plan_decision_id"],
                                "prompt": task["prompt"],
                                "acceptance_criteria": task["acceptance_criteria"],
                                "base_revision": task["base_revision"],
                                "created_at": "2026-11-27T02:00:00+00:00",
                                "workflow_required": true,
                            }),
                        );
                    }
                }
                if is_repair {
                    self.insert_event(
                        &request.project_alias,
                        repair_task_id,
                        "queued",
                        json!({"project_alias": request.project_alias}),
                        &request.actor,
                        None,
                        None,
                        false,
                    )?;
                }
                Ok(json!({
                    "status": "completed",
                    "task_id": request.task_id.to_string(),
                    "repair_task_id": if is_repair {
                        json!(repair_task_id.to_string())
                    } else {
                        Value::Null
                    },
                    "revision": revision,
                }))
            }
            _ => Err(WorkError::rejected(503, "unavailable")),
        }
    }
    fn scope_id(&self) -> u64 {
        self.scope
    }
    fn owner(&self) -> &str {
        &self.owner
    }
    fn project_lock(&mut self, _project: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        push_savepoint(&mut self.savepoints, &self.db, name);
        Ok(())
    }
    fn rollback_to_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        rollback_savepoint(&mut self.savepoints, &self.db, name)
    }
    fn release_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        release_savepoint(&mut self.savepoints, name)
    }
    fn notify_jobs(&mut self) -> Result<(), WorkError> {
        lock_db(&self.db).job_notifications += 1;
        Ok(())
    }
    fn insert_event(
        &mut self,
        project: &str,
        task_id: Uuid,
        kind: &str,
        payload: Value,
        actor: &Actor,
        cause: Option<&str>,
        cause_detail: Option<&str>,
        first: bool,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        record_event(
            &mut db,
            project,
            task_id,
            kind,
            payload,
            actor,
            cause,
            cause_detail,
            first,
        );
        Ok(())
    }
    fn workflow(
        &mut self,
        workflow_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflows
            .get(&workflow_id.to_string())
            .cloned())
    }
    fn task(&mut self, task_id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(&task_id.to_string())
            .cloned())
    }
    fn task_in_project(
        &mut self,
        project: &str,
        task_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(&task_id.to_string())
            .cloned()
            .filter(|t| {
                t["project_alias"].as_str() == Some(project)
                    || t["project"].as_str() == Some(project)
            }))
    }
    fn tasks_of_workflow(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .values()
            .filter(|t| t["workflow_id"] == json!(workflow_id.to_string()))
            .cloned()
            .collect())
    }
    fn lock_workflow_tasks(&mut self, _workflow_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn workflow_review(
        &mut self,
        workflow_review_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflow_reviews
            .get(&workflow_review_id.to_string())
            .cloned())
    }
    fn action(&mut self, action_id: Uuid, _for_update: bool) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .actions
            .get(&action_id.to_string())
            .cloned())
    }
    fn action_by_source(
        &mut self,
        workflow_id: Uuid,
        kind: &str,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .actions
            .values()
            .find(|a| {
                a["workflow_id"] == json!(workflow_id.to_string())
                    && a["kind"].as_str() == Some(kind)
                    && a["source_key"].as_str() == Some(source_key)
            })
            .cloned())
    }
    fn actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .actions
            .values()
            .filter(|a| {
                a["workflow_id"] == json!(workflow_id.to_string())
                    && (kind.is_none() || a["kind"].as_str() == kind)
                    && a["source_key"]
                        .as_str()
                        .map(|s| s.starts_with(prefix))
                        .unwrap_or(false)
            })
            .cloned()
            .collect())
    }
    fn count_actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> Result<i64, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .actions
            .values()
            .filter(|a| {
                a["workflow_id"] == json!(workflow_id.to_string())
                    && (kind.is_none() || a["kind"].as_str() == kind)
                    && a["source_key"]
                        .as_str()
                        .map(|s| s.starts_with(prefix))
                        .unwrap_or(false)
            })
            .count() as i64)
    }
    fn attempt(&mut self, task_id: Uuid, attempt_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .attempts
            .get(&attempt_id.to_string())
            .cloned()
            .filter(|a| a["task_id"] == json!(task_id.to_string())))
    }
    fn attempts_of_task(&mut self, task_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        let mut attempts: Vec<_> = db
            .attempts
            .values()
            .filter(|row| uuid_of(row, "task_id") == Some(task_id))
            .cloned()
            .collect();
        attempts.sort_by_key(|row| number(row, "attempt_no"));
        Ok(attempts)
    }
    fn receipt_by_id(
        &mut self,
        task_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .receipts
            .get(&receipt_id.to_string())
            .filter(|row| text(row, "task_id") == task_id.to_string())
            .cloned())
    }
    fn receipt_for_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .receipts
            .values()
            .find(|row| {
                text(row, "task_id") == task_id.to_string()
                    && text(row, "attempt_id") == attempt_id.to_string()
                    && number(row, "task_revision") == Some(task_revision)
            })
            .cloned())
    }
    fn review_row(
        &mut self,
        review_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reviews
            .get(&review_id.to_string())
            .cloned())
    }
    fn latest_local_review(
        &mut self,
        _project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reviews
            .values()
            .rev()
            .find(|r| {
                r["task_id"] == json!(task_id.to_string())
                    && r["attempt_id"] == json!(attempt_id.to_string())
            })
            .cloned())
    }
    fn plan_decision(&mut self, decision_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .plan_decisions
            .get(&decision_id.to_string())
            .cloned())
    }
    fn budget(&mut self, _project: &str, root_task_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .budgets
            .get(&root_task_id.to_string())
            .cloned())
    }
    fn readiness(&mut self, _policy_digests: Option<&[String]>) -> Result<Vec<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .readiness
            .clone())
    }
    fn role_granted(
        &mut self,
        workflow: Uuid,
        profile: &str,
        mode: &str,
    ) -> Result<bool, WorkError> {
        Ok(!lock_db(&self.db)
            .denied_workflow_roles
            .iter()
            .any(|(id, alias, grant_mode)| {
                *id == workflow && alias == profile && grant_mode == mode
            }))
    }
    fn policy_drifted(
        &mut self,
        _workflow_id: Uuid,
        _current_snapshot: &Value,
    ) -> Result<Option<bool>, WorkError> {
        // The harness seeds frozen snapshots as the current policy
        // by construction; a drift scenario seeds its own probe.
        Ok(Some(false))
    }
    fn artifact(&mut self, task_id: Uuid, attempt_id: Uuid) -> Result<Value, WorkError> {
        // The harness stores the artifact document on the
        // attempt row itself (content + result_sha256).
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.attempts
            .values()
            .find(|row| {
                text(row, "task_id") == task_id.to_string()
                    && (uuid_of(row, "id") == Some(attempt_id)
                        || uuid_of(row, "attempt_id") == Some(attempt_id))
            })
            .cloned()
            .ok_or_else(|| WorkError::rejected(404, "not_found"))
    }
    fn owner_continuation_used(&mut self, _workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn revival_floor(&mut self, _workflow_id: Uuid) -> Result<Option<String>, WorkError> {
        Ok(None)
    }
    fn retained_sources(&mut self, _workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn queue_count(&mut self, project: &str) -> Result<i64, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .tasks
            .values()
            .filter(|row| text(row, "project_alias") == project && text(row, "status") == "queued")
            .count() as i64)
    }
    fn max_review_no(&mut self, project: &str, task_id: Uuid) -> Result<Option<i64>, WorkError> {
        let db = lock_db(&self.db);
        let Some(task) = db.tasks.get(&task_id.to_string()) else {
            return Ok(None);
        };
        Ok(db
            .reviews
            .values()
            .filter(|row| {
                row["owner_id"] == task["owner_id"]
                    && text(row, "project_alias") == project
                    && uuid_of(row, "task_id") == Some(task_id)
            })
            .filter_map(|row| number(row, "review_no"))
            .max())
    }
    fn review_identity(
        &mut self,
        workflow_review_id: Uuid,
    ) -> Result<Option<(Uuid, Uuid)>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let Some(review) = db.workflow_reviews.get(&workflow_review_id.to_string()) else {
            return Ok(None);
        };
        let source = uuid_of(review, "source_task_id").unwrap_or_default();
        let workflow_id = text(review, "workflow_id");
        let root = db
            .workflows
            .get(workflow_id)
            .and_then(|row| uuid_of(row, "root_task_id"))
            .unwrap_or(source);
        Ok(Some((source, root)))
    }
    fn lock_task(&mut self, _task_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn lease_valid(&mut self, action_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .actions
            .get(&action_id.to_string())
            .is_some_and(|row| text(row, "status") == "leased"))
    }
    fn action_lease_state(
        &mut self,
        action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.actions.get(&action_id.to_string()).map(|row| {
            let token = row
                .get("lease_token")
                .and_then(Value::as_str)
                .map(str::to_string);
            let valid = text(row, "status") == "leased" && token.is_some();
            (text(row, "status").to_string(), token, valid)
        }))
    }
    fn workflow_state(&mut self, workflow_id: Uuid) -> Result<Option<(bool, String)>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflows
            .get(&workflow_id.to_string())
            .map(|w| {
                (
                    w["enabled"].as_bool().unwrap_or(true),
                    w["phase"].as_str().unwrap_or("").to_string(),
                )
            }))
    }
    fn revival_live(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| text(row, "workflow_id") == workflow_id.to_string())
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.tasks.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && matches!(text(row, "status"), "queued" | "running")
        }) || db.attempts.values().any(|row| {
            task_ids.contains(&text(row, "task_id").to_string())
                && row["reservation_active"].as_bool() == Some(true)
        }) || db.actions.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && matches!(text(row, "status"), "pending" | "leased")
        }))
    }
    fn operator_cancelled(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| text(row, "workflow_id") == workflow_id.to_string())
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.events.iter().any(|event| {
            let actor_kind = event
                .get("actor_kind")
                .and_then(Value::as_str)
                .or_else(|| event["payload"]["actor"]["kind"].as_str())
                .unwrap_or("");
            let actor_id = event
                .get("actor_id")
                .and_then(Value::as_str)
                .or_else(|| event["payload"]["actor"]["id"].as_str())
                .unwrap_or("");
            task_ids.contains(&text(event, "task_id").to_string())
                && matches!(text(event, "kind"), "cancelled" | "cancel_requested")
                && (actor_kind == "operator" || actor_id == "owner")
        }))
    }
    fn insert_task(&mut self, row: &Value) -> Result<(), WorkError> {
        let id = row["id"]
            .as_str()
            .ok_or_else(|| WorkError::rejected(400, "task row has no id"))?
            .to_string();
        self.db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .insert(id, row.clone());
        Ok(())
    }
    fn queue_workflow_review(&mut self, row: &Value) -> Result<Option<Uuid>, WorkError> {
        let id = row["workflow_review_id"]
            .as_str()
            .or_else(|| row["id"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if db.workflow_reviews.contains_key(&id) {
            return Ok(None);
        }
        let mut row = row.clone();
        row["workflow_review_id"] = json!(id);
        db.workflow_reviews.insert(id.clone(), row);
        Ok(Some(
            Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::new_v4()),
        ))
    }
    fn insert_action(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        let id = row["id"]
            .as_str()
            .or_else(|| row["action_id"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut db = lock_db(&self.db);
        let mut row = row.clone();
        row["id"] = json!(id);
        row["action_id"] = json!(id);
        if row.get("status").is_none() {
            row["status"] = json!("pending");
        }
        if row["created_at"].is_null() {
            row["created_at"] = json!(db.now_iso());
        }
        db.actions.insert(id.clone(), row);
        Uuid::parse_str(&id).map_err(|_| WorkError::rejected(400, "action id is not a uuid"))
    }
    fn insert_action_if_absent(&mut self, row: &Value) -> Result<(), WorkError> {
        let id = row["id"]
            .as_str()
            .or_else(|| row["action_id"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if let std::collections::btree_map::Entry::Vacant(slot) = db.actions.entry(id.clone()) {
            let mut row = row.clone();
            row["id"] = json!(id);
            slot.insert(row);
        }
        Ok(())
    }
    fn update_workflow(&mut self, workflow_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.workflows.get_mut(&workflow_id.to_string()) {
            Some(row) => {
                apply_set(row, set);
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn update_task(&mut self, task_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.tasks.get_mut(&task_id.to_string()) {
            Some(row) => {
                apply_set(row, set);
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn update_workflow_review(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.workflow_reviews.get_mut(&review_id.to_string()) {
            Some(row) => {
                if let (Some(dst), Some(src)) = (row.as_object_mut(), set.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn update_action(&mut self, action_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.actions.get_mut(&action_id.to_string()) {
            Some(row) => {
                if let (Some(dst), Some(src)) = (row.as_object_mut(), set.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn update_review_row(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.reviews.get_mut(&review_id.to_string()) {
            Some(row) => {
                if let (Some(dst), Some(src)) = (row.as_object_mut(), set.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn set_workflow_phase(
        &mut self,
        workflow_id: Uuid,
        phase: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.workflows.get_mut(&workflow_id.to_string()) {
            Some(w) if w["phase"].as_str() != Some(phase) => {
                w["phase"] = json!(phase);
                Ok(w["root_task_id"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok()))
            }
            _ => Ok(None),
        }
    }
    fn cancel_workflow_tasks(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut before = Vec::new();
        for t in db.tasks.values_mut() {
            if t["workflow_id"] == json!(workflow_id.to_string())
                && matches!(
                    t["status"].as_str(),
                    Some("queued") | Some("running") | Some("cancel_requested")
                )
            {
                before.push(t.clone());
                t["status"] = json!("cancelled");
            }
        }
        Ok(before)
    }
    fn escalate_workflow_tasks(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let now = db.now_iso();
        let mut before = Vec::new();
        for t in db.tasks.values_mut() {
            if t["workflow_id"] == json!(workflow_id.to_string())
                && matches!(t["status"].as_str(), Some("queued") | Some("running"))
            {
                before.push(t.clone());
                let current_rev = t["revision"].as_i64().unwrap_or(1);
                if t["status"].as_str() == Some("queued") {
                    t["status"] = json!("cancelled");
                    t["cancelled_at"] = json!(now);
                } else {
                    t["status"] = json!("cancel_requested");
                    t["cancelled_at"] = Value::Null;
                }
                t["revision"] = json!(current_rev + 1);
            }
        }
        Ok(before)
    }
    fn cancel_pending_actions(&mut self, _workflow_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn handoff_pending_actions(&mut self, _workflow_id: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn claim_action(&mut self, worker_id: &str) -> Result<Option<Value>, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let enabled: Vec<String> = db
            .workflows
            .values()
            .filter(|w| w["enabled"].as_bool() != Some(false))
            .map(|w| w["id"].as_str().unwrap_or("").to_string())
            .collect();
        let mut best: Option<String> = None;
        for (id, a) in db.actions.iter() {
            if a["status"].as_str() == Some("pending")
                && a["kind"].as_str() != Some("merge")
                && enabled
                    .iter()
                    .any(|w| w == a["workflow_id"].as_str().unwrap_or(""))
            {
                best = Some(id.clone());
                break;
            }
        }
        match best {
            Some(id) => {
                let row = db.actions.get_mut(&id).expect("claimed action row");
                row["status"] = json!("leased");
                row["leased_by"] = json!(worker_id);
                row["lease_token"] = json!(Uuid::new_v4().to_string());
                row["lease_expires_at"] = json!("2026-11-27T03:00:00+00:00");
                Ok(Some(row.clone()))
            }
            None => Ok(None),
        }
    }
    fn recover_workflows(&mut self) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .workflows
            .values()
            .filter(|row| {
                row["enabled"].as_bool() == Some(true) || text(row, "phase") == "escalated"
            })
            .cloned()
            .collect())
    }
    fn recover_tasks(&mut self, workflow_id: Uuid, project: &str) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .tasks
            .values()
            .filter(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && text(row, "project_alias") == project
            })
            .cloned()
            .collect())
    }
    fn peer_review_state(&mut self, _workflow_review_id: Uuid) -> Result<Option<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::peer_review_state not yet live")
    }
    fn reconciliation_exists(
        &mut self,
        _project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_str = task_id.to_string();
        let attempt_str = attempt_id.to_string();
        Ok(db
            .receipts
            .values()
            .any(|row| text(row, "task_id") == task_str && text(row, "attempt_id") == attempt_str))
    }
    fn latest_publication(&mut self, review_id: Uuid) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let review_key = review_id.to_string();
        let mut matches: Vec<Value> = db
            .publications
            .values()
            .filter(|row| {
                text(row, "review_id") == review_key || text(row, "source_review_id") == review_key
            })
            .cloned()
            .collect();
        matches.sort_by(|a, b| {
            text(a, "created_at")
                .cmp(text(b, "created_at"))
                .then_with(|| text(a, "publication_id").cmp(text(b, "publication_id")))
        });
        Ok(matches.pop())
    }
    fn merge_action_active(&mut self, publication_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let pub_key = publication_id.to_string();
        Ok(db.actions.values().any(|row| {
            text(row, "kind") == "merge"
                && text(row, "source_publication_id") == pub_key
                && matches!(text(row, "status"), "pending" | "leased")
        }))
    }
    fn ensure_decide_action(
        &mut self,
        _workflow_review_id: Uuid,
        _source_key: &str,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn hosted_merge_candidates(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let wf_key = workflow_id.to_string();
        Ok(db
            .publications
            .values()
            .filter(|pub_row| {
                if text(pub_row, "status") != "published" {
                    return false;
                }
                let matches_workflow = text(pub_row, "workflow_id") == wf_key
                    || db
                        .tasks
                        .get(text(pub_row, "task_id"))
                        .map(|task| text(task, "workflow_id") == wf_key)
                        .unwrap_or(false);
                if !matches_workflow {
                    return false;
                }
                let pub_id = text(pub_row, "publication_id");
                !db.actions.values().any(|action| {
                    text(action, "kind") == "merge"
                        && text(action, "source_publication_id") == pub_id
                })
            })
            .cloned()
            .collect())
    }
    fn insert_merge_action(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        publication_id: Uuid,
        commit_sha: &str,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let pub_key = publication_id.to_string();
        if db.actions.values().any(|row| {
            text(row, "kind") == "merge" && text(row, "source_publication_id") == pub_key
        }) {
            return Ok(());
        }
        let pub_row = db.publications.get(&pub_key).cloned().unwrap_or(json!({}));
        let review_id = text(&pub_row, "review_id").to_string();
        let review_row = db.reviews.get(&review_id).cloned().unwrap_or(json!({}));
        let wf_row = db
            .workflows
            .get(&workflow_id.to_string())
            .cloned()
            .unwrap_or(json!({}));
        let action_id = Uuid::new_v4().to_string();
        let now = db.now_iso();
        db.actions.insert(
            action_id.clone(),
            json!({
                "action_id": action_id,
                "merge_id": action_id,
                "workflow_id": workflow_id.to_string(),
                "project_alias": project,
                "kind": "merge",
                "status": "pending",
                "source_publication_id": pub_key,
                "target_publication_id": pub_row.get("target_publication_id").cloned().unwrap_or_else(|| json!(pub_key)),
                "review_id": review_id,
                "task_id": text(&pub_row, "task_id"),
                "candidate_commit": commit_sha,
                "pr_url": pub_row.get("pr_url").cloned().unwrap_or(Value::Null),
                "gate_manifest_sha256": review_row.get("gate_manifest_sha256").cloned().unwrap_or(Value::Null),
                "policy_digest": wf_row.get("policy_digest").cloned().unwrap_or_else(|| json!(pub_row.get("policy_digest").cloned().unwrap_or(Value::Null))),
                "merge_method": "merge",
                "created_at": now,
            }),
        );
        Ok(())
    }
    fn workflow_busy(
        &mut self,
        workflow_id: Uuid,
        check: forge_work::workflow_tx::BusyCheck,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(check, forge_work::workflow_tx::BusyCheck::NativeCiRecovery) {
            let in_workflow = |row: &Value| uuid_of(row, "workflow_id") == Some(workflow_id);
            let attached =
                |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(in_workflow);
            return Ok(db.tasks.values().any(|row| {
                in_workflow(row)
                    && matches!(
                        text(row, "status"),
                        "queued"
                            | "running"
                            | "cancel_requested"
                            | "failed"
                            | "needs_reconcile"
                            | "quota_blocked"
                            | "blocked_auth"
                            | "blocked_permission"
                            | "cancelled"
                    )
            }) || db.attempts.values().any(|row| {
                attached(row)
                    && (text(row, "phase") != "stopped"
                        || row["reservation_active"] == true
                        || !row["lease_expires_at"].is_null())
            }) || db.actions.values().any(|row| {
                in_workflow(row) && matches!(text(row, "status"), "pending" | "leased")
            }) || db.reviews.values().any(|row| {
                attached(row) && matches!(text(row, "status"), "pending" | "checking")
            }) || db.publications.values().any(|row| {
                attached(row)
                    && matches!(text(row, "status"), "pending" | "checking" | "publishing")
            }));
        }
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| text(row, "workflow_id") == workflow_id.to_string())
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.attempts.values().any(|row| {
            task_ids.contains(&text(row, "task_id").to_string())
                && row["reservation_active"].as_bool() == Some(true)
        }) || db.actions.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && matches!(text(row, "status"), "pending" | "leased")
        }) || db.tasks.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && matches!(text(row, "status"), "queued" | "running")
        }))
    }
    fn writer_active(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| text(row, "workflow_id") == workflow_id.to_string())
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.attempts.values().any(|row| {
            task_ids.contains(&text(row, "task_id").to_string())
                && row["reservation_active"].as_bool() == Some(true)
        }))
    }
    fn amend_policy_available(&mut self) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn allowance_workflows(
        &mut self,
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::allowance_workflows not yet live")
    }
    fn allowance_manual_tasks(
        &mut self,
        _repair_policy: &Value,
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::allowance_manual_tasks not yet live")
    }
    fn amend_retry_allowance(
        &mut self,
        _project: &str,
        _root_task_id: Uuid,
        _policy: &Value,
    ) -> Result<(), WorkError> {
        unimplemented!("saga harness: WorkflowTx::amend_retry_allowance not yet live")
    }
    fn control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .control_receipts
            .get(&format!("{project}:{task_id}:{idempotency_key}"))
            .cloned())
    }
    fn deadline_witnessed(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        deadline_at: &str,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.attempts.values().any(|row| {
            text(row, "task_id") == task_id.to_string()
                && (uuid_of(row, "id") == Some(attempt_id)
                    || uuid_of(row, "attempt_id") == Some(attempt_id))
                && text(row, "deadline_at") == deadline_at
        }))
    }
    fn blocked_event(&mut self, task_id: Uuid, started_at: &str) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.events.iter().any(|event| {
            uuid_of(event, "task_id") == Some(task_id)
                && text(event, "occurred_at") >= started_at
                && matches!(
                    text(event, "kind"),
                    "quota_blocked" | "blocked_permission" | "blocked_auth" | "cancelled"
                )
        }))
    }
    fn sibling_failure(&mut self, workflow_id: Uuid, task_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.tasks.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && uuid_of(row, "id") != Some(task_id)
                && matches!(
                    text(row, "status"),
                    "failed"
                        | "needs_reconcile"
                        | "blocked_auth"
                        | "blocked_permission"
                        | "quota_blocked"
                        | "cancelled"
                )
        }))
    }
    fn legacy_deadline_actions(
        &mut self,
        _workflow_id: Uuid,
        _project: &str,
        _task_id: Uuid,
        _attempt_started_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::legacy_deadline_actions not yet live")
    }
    fn retained_resume_receipt(
        &mut self,
        _task_id: Uuid,
        _receipt_id: Uuid,
        _idempotency_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::retained_resume_receipt not yet live")
    }
    fn action_by_source_review(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        kind: &str,
        source_key: &str,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .actions
            .values()
            .find(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && uuid_of(row, "workflow_review_id") == Some(review_id)
                    && text(row, "kind") == kind
                    && text(row, "source_key") == source_key
            })
            .cloned())
    }
    fn insert_workflow_review(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        let id = row["workflow_review_id"]
            .as_str()
            .or_else(|| row["id"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut row = row.clone();
        row["workflow_review_id"] = json!(id);
        if row.get("status").is_none() {
            row["status"] = json!("pending");
        }
        self.db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflow_reviews
            .insert(id.clone(), row);
        Uuid::parse_str(&id)
            .map_err(|_| WorkError::rejected(400, "workflow review id is not a uuid"))
    }
    fn insert_readiness_successor(
        &mut self,
        review_id: Uuid,
        receipt_id: Uuid,
        summary: &str,
    ) -> Result<Uuid, WorkError> {
        let mut db = lock_db(&self.db);
        let source = db
            .reviews
            .get(&review_id.to_string())
            .ok_or_else(|| WorkError::store("insert_readiness_successor returned no id"))?;
        let id = Uuid::new_v4();
        let mut successor = json!({
            "review_id": id.to_string(),
            "reconciliation_receipt_id": receipt_id.to_string(),
            "previous_review_id": review_id.to_string(),
            "review_no": number(source, "review_no").unwrap_or(0) + 1,
            "status": "pending",
            "summary": summary,
        });
        for column in [
            "owner_id",
            "project_alias",
            "task_id",
            "attempt_id",
            "plan_decision_id",
            "scope_plan_decision_id",
            "base_revision",
            "workspace_digest",
            "parent_result_sha256",
            "source_revision",
            "round",
            "stagnant_rounds",
            "infrastructure_retries",
            "findings",
            "verified_finding_ids",
            "verification",
            "phase",
            "owner_decision",
        ] {
            successor[column] = source[column].clone();
        }
        if let Some(verification) = successor["verification"].as_object_mut() {
            verification.remove("failure_stage");
            verification.remove("exception_type");
        }
        db.reviews.insert(id.to_string(), successor);
        Ok(id)
    }
    fn model_route_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut rows: Vec<Value> = db
            .actions
            .values()
            .filter(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && text(row, "project_alias") == project
                    && text(row, "source_key").starts_with("provider-model-route:")
                    && text(row, "status") == "completed"
            })
            .cloned()
            .collect();
        rows.sort_by(|a, b| text(a, "created_at").cmp(text(b, "created_at")));
        rows.truncate(2);
        Ok(rows)
    }
    fn newer_plan_task_exists(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
        created_at: &str,
        or_equal: bool,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.tasks.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && text(row, "project_alias") == project
                && uuid_of(row, "id") != Some(task_id)
                && (text(row, "mode") == "plan" || text(row, "mode") == "implement")
                && (text(row, "created_at") > created_at
                    || (or_equal && text(row, "created_at") == created_at))
        }))
    }
    fn workflow_task_blocked(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.tasks.values().any(|row| {
            text(row, "workflow_id") == workflow_id.to_string()
                && text(row, "project_alias") == project
                && matches!(
                    text(row, "status"),
                    "cancelled"
                        | "cancel_requested"
                        | "blocked_auth"
                        | "blocked_permission"
                        | "needs_reconcile"
                )
        }))
    }
    fn operator_cancel_event_exists(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| text(row, "workflow_id") == workflow_id.to_string())
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.events.iter().any(|event| {
            task_ids.contains(&text(event, "task_id").to_string())
                && matches!(text(event, "kind"), "cancelled" | "cancel_requested")
        }))
    }
    fn successful_route_attempt(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        profile: &str,
        model: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .tasks
            .values()
            .filter(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && text(row, "project_alias") == project
            })
            .map(|row| text(row, "id").to_string())
            .collect();
        Ok(db.attempts.values().find_map(|row| {
            (task_ids.contains(&text(row, "task_id").to_string())
                && text(row, "agent_profile") == profile
                && row.get("model").and_then(Value::as_str) == Some(model)
                && matches!(
                    text(row, "outcome"),
                    "awaiting_review" | "published" | "completed"
                ))
            .then(|| uuid_of(row, "id"))
            .flatten()
        }))
    }
    fn quota_resume_used(&mut self, workflow_id: Uuid, episode: &str) -> Result<i64, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .actions
            .values()
            .filter(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && text(row, "status") == "completed"
                    && text(row, "source_key").contains(episode)
            })
            .count() as i64)
    }
    fn workflow_review_open(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflow_reviews
            .values()
            .any(|r| {
                r["workflow_id"] == json!(workflow_id.to_string())
                    && matches!(r["status"].as_str(), Some("pending") | Some("reviewing"))
            }))
    }
    fn plan_resume_exists(
        &mut self,
        _project: &str,
        root_task_id: Uuid,
        plan_id: Uuid,
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.plan_decisions.values().any(|row| {
            text(row, "root_task_id") == root_task_id.to_string()
                && text(row, "plan_id") == plan_id.to_string()
        }))
    }
    fn readiness_for_worker(
        &mut self,
        _worker_id: &str,
        _incarnation: Uuid,
        _policy_digest: &str,
        _activated_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::readiness_for_worker not yet live")
    }
    fn binary_pin_busy(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _task_id: Uuid,
        _created_at: &str,
    ) -> Result<bool, WorkError> {
        unimplemented!("saga harness: WorkflowTx::binary_pin_busy not yet live")
    }
    fn insert_action_returning(&mut self, row: &Value) -> Result<Option<Uuid>, WorkError> {
        let id = row["id"]
            .as_str()
            .or_else(|| row["action_id"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if db.actions.contains_key(&id) {
            return Ok(None);
        }
        let mut row = row.clone();
        row["id"] = json!(id);
        db.actions.insert(id.clone(), row);
        Ok(Some(
            Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::new_v4()),
        ))
    }
    fn handoff_actions(&mut self, project: &str, workflow: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self.completed_handoffs(project, workflow))
    }
    fn quota_source_attempt(
        &mut self,
        project: &str,
        profile: &str,
        model: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.stopped_quota_source(project, profile, model))
    }
    fn handoff_busy(&mut self, workflow: Uuid, task: Uuid) -> Result<bool, WorkError> {
        Ok(handoff::busy(&lock_db(&self.db), workflow, task))
    }
    fn latest_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        // Compact fixture rows inherit their enclosing task's scope. Explicit
        // owner and project columns represent the persisted PostgreSQL row.
        let task = db.tasks.get(&task_id.to_string());
        Ok(db
            .receipts
            .values()
            .filter(|r| {
                let project_column = r
                    .get("project_alias")
                    .or_else(|| task.and_then(|t| t.get("project_alias")));
                let owner_column = r
                    .get("owner_id")
                    .or_else(|| task.and_then(|t| t.get("owner_id")));
                uuid_of(r, "task_id") == Some(task_id)
                    && uuid_of(r, "attempt_id") == Some(attempt_id)
                    && project_column.is_none_or(|p| p == project)
                    && db
                        .workflow_tx_owner
                        .as_ref()
                        .is_none_or(|owner| owner_column.is_none_or(|p| p == owner.as_str()))
            })
            .max_by_key(|r| {
                (
                    forge_work::workflow_ingress::parse_ts(text(r, "created_at")),
                    uuid_of(r, "receipt_id").or_else(|| uuid_of(r, "id")),
                )
            })
            .cloned())
    }
    fn correction_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
        receipt_id: Option<Uuid>,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .receipts
            .values()
            .filter(|row| {
                row["owner_id"] == "owner"
                    && row["project_alias"] == project
                    && uuid_of(row, "task_id") == Some(task_id)
                    && uuid_of(row, "attempt_id") == Some(attempt_id)
                    && number(row, "task_revision") == Some(task_revision)
                    && receipt_id.is_none_or(|id| uuid_of(row, "receipt_id") == Some(id))
            })
            .max_by(|left, right| text(left, "created_at").cmp(text(right, "created_at")))
            .cloned())
    }
    fn any_live_attempt(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        Ok(db.attempts.values().any(|row| {
            let task = db.tasks.get(text(row, "task_id"));
            task.is_some_and(|task| uuid_of(task, "workflow_id") == Some(workflow_id))
                && (row["reservation_active"] == true || !row["lease_expires_at"].is_null())
        }))
    }
    fn correction_busy(
        &mut self,
        workflow_id: Uuid,
        action_id: Option<Uuid>,
    ) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let matching_task = |task: &Value| uuid_of(task, "workflow_id") == Some(workflow_id);
        let attached = |row: &Value| {
            db.tasks
                .get(text(row, "task_id"))
                .is_some_and(matching_task)
        };
        Ok(db.tasks.values().any(|row| {
            matching_task(row)
                && matches!(
                    text(row, "status"),
                    "queued" | "running" | "cancel_requested"
                )
        }) || db.actions.values().any(|row| {
            uuid_of(row, "workflow_id") == Some(workflow_id)
                && matches!(text(row, "status"), "pending" | "leased")
                && !action_id.is_some_and(|id| uuid_of(row, "action_id") == Some(id))
        }) || db.publications.values().any(|row| {
            attached(row) && matches!(text(row, "status"), "pending" | "checking" | "publishing")
        }) || db
            .reviews
            .values()
            .any(|row| attached(row) && matches!(text(row, "status"), "pending" | "checking")))
    }
    fn correction_replay_actions(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .actions
            .values()
            .filter(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && text(row, "source_key").starts_with("peer-reviewer-correction:")
                    && uuid_of(&row["intent"]["request"], "task_id") == Some(task_id)
                    && row["intent"]["request"]["idempotency_key"] == idempotency_key
            })
            .take(2)
            .cloned()
            .collect())
    }
    fn superseding_available(&mut self) -> Result<bool, WorkError> {
        Ok(lock_db(&self.db).superseding_schema)
    }
    fn superseding_busy(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let in_workflow = |row: &Value| uuid_of(row, "workflow_id") == Some(workflow_id);
        let attached = |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(in_workflow);
        Ok(db.attempts.values().any(|row| {
            attached(row)
                && (text(row, "phase") != "stopped"
                    || row["reservation_active"] == true
                    || !row["lease_expires_at"].is_null())
        }) || db.tasks.values().any(|row| {
            in_workflow(row)
                && matches!(
                    text(row, "status"),
                    "queued"
                        | "running"
                        | "cancel_requested"
                        | "failed"
                        | "needs_reconcile"
                        | "quota_blocked"
                        | "blocked_auth"
                        | "blocked_permission"
                        | "cancelled"
                )
        }) || db.publications.values().any(attached)
            || db
                .reviews
                .values()
                .any(|row| attached(row) && matches!(text(row, "status"), "pending" | "checking")))
    }
    fn deciding_action(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        self.action_by_source_review(workflow_id, review_id, "decide", source_key, true)
    }
    fn other_actions_busy(
        &mut self,
        workflow_id: Uuid,
        action_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(lock_db(&self.db).actions.values().any(|row| {
            uuid_of(row, "workflow_id") == Some(workflow_id)
                && uuid_of(row, "action_id") != Some(action_id)
                && matches!(text(row, "status"), "pending" | "leased")
        }))
    }
    fn feedback_packet(
        &mut self,
        feedback_id: Uuid,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        let owner = db
            .tasks
            .get(&task_id.to_string())
            .map(|row| &row["owner_id"]);
        Ok(db
            .feedback
            .get(&feedback_id.to_string())
            .filter(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && row["project_alias"] == project
                    && owner == Some(&row["owner_id"])
            })
            .cloned())
    }
    fn feedback_review(
        &mut self,
        project: &str,
        task_id: Uuid,
        review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        let owner = db
            .tasks
            .get(&task_id.to_string())
            .map(|row| &row["owner_id"]);
        Ok(db
            .reviews
            .get(&review_id.to_string())
            .filter(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && text(row, "project_alias") == project
                    && owner == Some(&row["owner_id"])
            })
            .cloned())
    }
    fn recovery_busy(&mut self, workflow_id: Uuid, task_id: Uuid) -> Result<bool, WorkError> {
        if self.any_live_attempt(workflow_id)? || self.correction_busy(workflow_id, None)? {
            return Ok(true);
        }
        let db = lock_db(&self.db);
        Ok(db.tasks.values().any(|row| {
            uuid_of(row, "id") != Some(task_id)
                && uuid_of(row, "workflow_id") == Some(workflow_id)
                && matches!(
                    text(row, "status"),
                    "failed"
                        | "needs_reconcile"
                        | "quota_blocked"
                        | "blocked_auth"
                        | "blocked_permission"
                        | "cancelled"
                )
        }))
    }
    fn recovery_budget(&mut self, workflow_id: Uuid) -> Result<Value, WorkError> {
        let db = lock_db(&self.db);
        let actions: Vec<_> = feedback_retry_actions(&db, workflow_id).collect();
        let ready = actions
            .iter()
            .map(|row| text(row, "created_at"))
            .max()
            .is_none_or(|last| last <= feedback_backoff_cutoff(&db).as_str());
        Ok(json!({"used": actions.len(), "ready": ready}))
    }
    fn recovery_attempt_ready(&mut self, finished_at: &str) -> Result<bool, WorkError> {
        Ok(finished_at <= feedback_backoff_cutoff(&lock_db(&self.db)).as_str())
    }
    fn feedback_resume_used(
        &mut self,
        workflow_id: Uuid,
        feedback_id: &str,
    ) -> Result<i64, WorkError> {
        let db = lock_db(&self.db);
        Ok(feedback_retry_actions(&db, workflow_id)
            .filter(|row| {
                row["status"] == "completed" && row["intent"]["feedback_id"] == feedback_id
            })
            .count() as i64)
    }
    fn needs_reconcile_witness(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: &str,
        finished_at: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .events
            .iter()
            .filter(|row| {
                row["project_alias"] == project
                    && uuid_of(row, "task_id") == Some(task_id)
                    && row["kind"] == "needs_reconcile"
                    && row["payload"]["attempt_id"] == attempt_id
                    && text(row, "occurred_at") >= finished_at
            })
            .max_by_key(|row| number(row, "sequence"))
            .and_then(|row| uuid_of(row, "event_id")))
    }
    fn previous_attempt_id(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        _attempt_no: i64,
    ) -> Result<Option<Uuid>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::previous_attempt_id not yet live")
    }
    fn author_feedback_proof(
        &mut self,
        _attempt_id: Uuid,
        _kind: &str,
    ) -> Result<Option<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::author_feedback_proof not yet live")
    }
    fn owner_source_history(
        &mut self,
        workflow_id: Uuid,
        source_key: &str,
        source_pattern: &str,
        policies: &[String],
        limit: i64,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        let mut rows: Vec<_> = workflow_decide_rows(&db, workflow_id)
            .filter(|row| {
                text(row, "source_key") == source_key
                    || matches_source(row, source_pattern)
                    || policies
                        .iter()
                        .any(|policy| text(&row["intent"], "policy") == policy)
            })
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            (text(a, "created_at"), text(a, "action_id"))
                .cmp(&(text(b, "created_at"), text(b, "action_id")))
        });
        rows.truncate(
            usize::try_from(limit).map_err(|_| WorkError::store("invalid history limit"))?,
        );
        Ok(rows)
    }
    fn owner_followup_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
        task_id: &str,
        idempotency_key: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(workflow_decide_rows(&db, workflow_id)
            .filter(|row| {
                text(row, "project_alias") == project
                    && (matches_source(row, source_pattern)
                        || text(&row["intent"], "policy") == policy)
                    && text(&row["intent"]["request"], "task_id") == task_id
                    && text(&row["intent"]["request"], "idempotency_key") == idempotency_key
            })
            .take(2)
            .cloned()
            .collect())
    }
    fn owner_followup_orphaned(
        &mut self,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
    ) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let orphaned = workflow_decide_rows(&db, workflow_id).any(|row| {
            matches_source(row, source_pattern) || text(&row["intent"], "policy") == policy
        });
        Ok(orphaned)
    }
    fn owner_workflow_busy(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let workflow = &db.workflows[&workflow_id.to_string()];
        let belongs = |task: &Value| {
            uuid_of(task, "workflow_id") == Some(workflow_id)
                && task["owner_id"] == workflow["owner_id"]
        };
        let has_task = |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(belongs);
        Ok(db.tasks.values().any(|task| {
            belongs(task)
                && matches!(
                    text(task, "status"),
                    "queued" | "running" | "cancel_requested"
                )
        }) || db.attempts.values().any(|row| {
            has_task(row)
                && (row["reservation_active"] == true || !row["lease_expires_at"].is_null())
        }) || db.actions.values().any(|row| {
            uuid_of(row, "workflow_id") == Some(workflow_id)
                && row["owner_id"] == workflow["owner_id"]
                && matches!(text(row, "status"), "pending" | "leased")
        }) || db.publications.values().any(|row| {
            has_task(row) && matches!(text(row, "status"), "pending" | "checking" | "publishing")
        }) || db
            .reviews
            .values()
            .any(|row| has_task(row) && matches!(text(row, "status"), "pending" | "checking")))
    }
    fn deadline_retry_count(&mut self, workflow_id: Uuid) -> Result<i64, WorkError> {
        let db = lock_db(&self.db);
        let count = workflow_decide_rows(&db, workflow_id)
            .filter(|row| {
                text(row, "status") == "completed" && matches_source(row, "native-deadline-retry:%")
            })
            .count();
        Ok(count as i64)
    }
    fn verification_retries_sum(
        &mut self,
        workflow_id: Uuid,
        excluded_review_id: Uuid,
    ) -> Result<i64, WorkError> {
        let db = lock_db(&self.db);
        let owner = db
            .workflows
            .get(&workflow_id.to_string())
            .map(|row| &row["owner_id"]);
        Ok(db
            .reviews
            .values()
            .filter(|row| {
                uuid_of(row, "review_id") != Some(excluded_review_id)
                    && db.tasks.get(text(row, "task_id")).is_some_and(|task| {
                        uuid_of(task, "workflow_id") == Some(workflow_id)
                            && owner == Some(&task["owner_id"])
                            && task["owner_id"] == row["owner_id"]
                            && task["project_alias"] == row["project_alias"]
                    })
            })
            .filter_map(|row| {
                let previous = db.reviews.get(text(row, "previous_review_id"))?;
                Some(
                    (number(row, "infrastructure_retries")?
                        - number(previous, "infrastructure_retries")?)
                    .max(0),
                )
            })
            .sum())
    }
    fn receipt_review_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        review_id: &str,
        policies: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(workflow_decide_rows(&db, workflow_id)
            .filter(|row| {
                text(row, "project_alias") == project
                    && text(&row["finish_receipt"]["receipt"], "review_id") == review_id
                    && policies
                        .iter()
                        .any(|policy| text(&row["intent"], "policy") == policy)
            })
            .cloned()
            .collect())
    }
    fn latest_review(&mut self, project: &str, task_id: Uuid) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        let owner = db
            .tasks
            .get(&task_id.to_string())
            .map(|row| &row["owner_id"]);
        Ok(db
            .reviews
            .values()
            .filter(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && text(row, "project_alias") == project
                    && owner == Some(&row["owner_id"])
            })
            .max_by_key(|row| number(row, "review_no"))
            .cloned())
    }
    fn peer_for_source_review(
        &mut self,
        workflow_id: Uuid,
        source_task_id: Uuid,
        source_review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .workflow_reviews
            .values()
            .filter(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && uuid_of(row, "source_task_id") == Some(source_task_id)
                    && uuid_of(row, "source_review_id") == Some(source_review_id)
                    && text(row, "target_kind") == "code"
                    && text(row, "status") == "decided"
            })
            .max_by(|a, b| text(a, "created_at").cmp(text(b, "created_at")))
            .cloned())
    }
    fn decided_action_for_review(
        &mut self,
        workflow_id: Uuid,
        workflow_review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        let row = workflow_decide_rows(&db, workflow_id)
            .find(|row| {
                uuid_of(row, "workflow_review_id") == Some(workflow_review_id)
                    && text(row, "status") == "completed"
            })
            .cloned();
        Ok(row)
    }
    fn critic_attempt_binding(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let Some(task) = self.task_in_project(project, task_id, true)? else {
            return Ok(None);
        };
        Ok(self.attempt(task_id, attempt_id)?.filter(|row| {
            text(row, "project_alias") == project && row["owner_id"] == task["owner_id"]
        }))
    }
    fn owner_capability(&mut self) -> Result<Option<Value>, WorkError> {
        Ok(lock_db(&self.db).owner_capability.clone())
    }
    fn insert_control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        action: &str,
        idempotency_key: &str,
        intent_digest: &str,
        base_revision: i64,
        result_revision: i64,
        receipt: &Value,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.control_receipts.insert(
            format!("{project}:{task_id}:{idempotency_key}"),
            json!({
                "project_alias": project,
                "task_id": task_id.to_string(),
                "action": action,
                "idempotency_key": idempotency_key,
                "intent_digest": intent_digest,
                "base_revision": base_revision,
                "result_revision": result_revision,
                "receipt_json": receipt,
            }),
        );
        Ok(())
    }
    fn owner_queue_task(
        &mut self,
        project: &str,
        task_id: Uuid,
        workspace_digest: &str,
        feedback_id: Uuid,
        feedback_sha256: &str,
        note: &str,
    ) -> Result<Option<i64>, WorkError> {
        let mut db = lock_db(&self.db);
        let key = task_id.to_string();
        let Some(task) = db
            .tasks
            .get(&key)
            .filter(|row| text(row, "project_alias") == project)
        else {
            return Ok(None);
        };
        let revision = number(task, "revision")
            .ok_or_else(|| WorkError::store("task revision is missing"))?
            + 1;
        let updated_at = db.now_iso();
        apply_set(
            db.tasks.get_mut(&key).unwrap(),
            &json!({
                "status": "queued",
                "revision": revision,
                "resume_workspace_digest": workspace_digest,
                "feedback_id": feedback_id.to_string(),
                "feedback_sha256": feedback_sha256,
                "legacy_resume_note": note,
                "auto_repair": false,
                "workflow_feedback_review_id": null,
                "workflow_feedback_sha256": null,
                "updated_at": updated_at,
            }),
        );
        Ok(Some(revision))
    }
    fn make_feedback(
        &mut self,
        review_id: Uuid,
        task_id: Uuid,
        summary: &str,
        findings: &Value,
    ) -> Result<Option<Uuid>, WorkError> {
        let mut db = lock_db(&self.db);
        let review = db
            .reviews
            .get(&review_id.to_string())
            .ok_or_else(|| WorkError::not_found("review"))?;
        let task = db
            .tasks
            .get(&task_id.to_string())
            .filter(|task| {
                task["project_alias"] == review["project_alias"]
                    && task["owner_id"] == review["owner_id"]
            })
            .ok_or_else(|| WorkError::not_found("task"))?;
        let workspace_digest = if uuid_of(task, "repair_source_review_id") == Some(review_id) {
            &review["verification"]["candidate_workspace_digest"]
        } else {
            &review["workspace_digest"]
        };
        let root = uuid_of(task, "repair_root_task_id")
            .unwrap_or(task_id)
            .to_string();
        let round = db
            .budgets
            .get(&root)
            .and_then(|row| number(row, "repair_rounds"))
            .or_else(|| number(review, "round"))
            .unwrap_or(0)
            + 1;
        let approved_plan = if review["plan_decision_id"].is_null() {
            &review["scope_plan_decision_id"]
        } else {
            &review["plan_decision_id"]
        };
        let findings: Vec<_> = findings
            .as_array()
            .ok_or_else(|| WorkError::store("feedback findings must be an array"))?
            .iter()
            .filter(|finding| {
                !review["verified_finding_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&finding["finding_id"]))
            })
            .take(3)
            .cloned()
            .collect();
        let id = Uuid::new_v4();
        let payload = json!({
            "version": 1, "feedback_id": id.to_string(), "task_id": task_id.to_string(),
            "parent_attempt_id": review["attempt_id"], "plan_decision_id": approved_plan,
            "source_revision": review["source_revision"], "parent_result_sha256": review["parent_result_sha256"],
            "reconciliation_receipt_id": review["reconciliation_receipt_id"], "workspace_digest": workspace_digest,
            "workspace_digest_kind": if uuid_of(review, "task_id") == Some(task_id) {"native_receipt"} else {"candidate_tree"},
            "candidate_commit": review["candidate_commit"], "integration_base": review["base_revision"],
            "gate_manifest_sha256": review["gate_manifest_sha256"], "round": round,
            "disposition": "repair", "agent_profile": task["agent_profile"], "summary": summary,
            "findings": findings,
        }).to_string();
        let digest = forge_work::canonical::sha256_hex(payload.as_bytes());
        db.feedback.insert(
            id.to_string(),
            json!({"feedback_json": payload, "feedback_sha256": digest}),
        );
        Ok(Some(id))
    }
    fn feedback_by_id(&mut self, feedback_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(lock_db(&self.db)
            .feedback
            .get(&feedback_id.to_string())
            .cloned())
    }
    fn clear_pending_review(
        &mut self,
        review_id: Uuid,
        previous_review_id: Uuid,
    ) -> Result<u64, WorkError> {
        let mut db = lock_db(&self.db);
        let Some(row) = db.reviews.get_mut(&review_id.to_string()).filter(|row| {
            text(row, "status") == "pending"
                && uuid_of(row, "previous_review_id") == Some(previous_review_id)
        }) else {
            return Ok(0);
        };
        apply_set(
            row,
            &json!({
                "candidate_commit": null, "gate_manifest_sha256": null,
                "verification": {}, "owner_decision": null,
            }),
        );
        Ok(1)
    }
    fn workflow_root(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Option<Uuid>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .workflows
            .get(&workflow_id.to_string())
            .filter(|row| row["owner_id"] == self.owner && row["project_alias"] == project)
            .and_then(|row| uuid_of(row, "root_task_id")))
    }
    fn task_workflow(&mut self, project: &str, task_id: Uuid) -> Result<Option<Uuid>, WorkError> {
        Ok(self
            .task_in_project(project, task_id, false)?
            .filter(|task| task["owner_id"] == self.owner)
            .and_then(|row| uuid_of(&row, "workflow_id")))
    }
    fn continuation_source(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        root_task_id: Uuid,
    ) -> Result<Value, WorkError> {
        let db = lock_db(&self.db);
        let tasks: Vec<&Value> = db
            .tasks
            .values()
            .filter(|row| uuid_of(row, "workflow_id") == Some(workflow_id))
            .collect();
        let attached = |row: &Value| {
            text(row, "project_alias") == project
                && tasks.iter().any(|task| task["id"] == row["task_id"])
        };
        let attempts: Vec<_> = db.attempts.values().filter(|row| attached(row)).collect();
        let stops: Vec<_> = db.receipts.values().filter(|row| attached(row)).collect();
        let mut events: Vec<_> = db.events.iter().filter(|row| attached(row)).collect();
        events.sort_by_key(|row| (text(row, "task_id"), number(row, "sequence")));
        let mut controls: Vec<_> = db
            .control_receipts
            .values()
            .filter(|row| attached(row))
            .collect();
        controls.sort_by_key(|row| (text(row, "task_id"), text(row, "idempotency_key")));
        Ok(json!({
            "tasks": tasks, "attempts": attempts, "events": events, "stops": stops, "controls": controls,
            "repair_budget": db.budgets.get(&root_task_id.to_string()),
        }))
    }
    fn delivery_head(&mut self, _project: &str) -> Result<Option<String>, WorkError> {
        Ok(lock_db(&self.db).main_head.clone())
    }
    fn continuation_receipt_action(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        kind: Option<&str>,
    ) -> Result<Option<Uuid>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .actions
            .values()
            .find(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && kind.is_none_or(|kind| text(row, "kind") == kind)
                    && row["status"] == "completed"
                    && text(row, "source_key")
                        .starts_with(forge_work::workflow_continuation::CONTINUATION_PREFIX)
                    && uuid_of(&row["finish_receipt"]["receipt"], "task_id") == Some(task_id)
            })
            .and_then(|row| uuid_of(row, "action_id")))
    }
    fn startup_action_intent(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .actions
            .values()
            .find(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && row["kind"] == "decide"
                    && row["status"] == "completed"
                    && text(row, "source_key").starts_with("unstarted-plan-resume:")
                    && uuid_of(&row["finish_receipt"]["receipt"], "task_id") == Some(task_id)
            })
            .map(|row| row["intent"].clone()))
    }
    fn reviews_of_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .reviews
            .values()
            .filter(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && uuid_of(row, "attempt_id") == Some(attempt_id)
            })
            .cloned()
            .collect())
    }
    fn result_chunk_count(&mut self, attempt_id: Uuid) -> Result<i64, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .attempt_result_chunks
            .get(&attempt_id)
            .map_or(0, |chunks| chunks.len() as i64))
    }
    fn workflow_review_decided_plan(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .workflow_reviews
            .values()
            .filter(|row| {
                uuid_of(row, "workflow_id") == Some(workflow_id)
                    && row["target_kind"] == "plan"
                    && row["status"] == "decided"
                    && uuid_of(row, "source_task_id") == Some(task_id)
                    && uuid_of(row, "source_attempt_id") == Some(attempt_id)
            })
            .cloned()
            .collect())
    }
    fn plan_receipt_digest(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> Result<Option<String>, WorkError> {
        Ok(self
            .receipt_for_attempt(task_id, attempt_id, task_revision)?
            .and_then(|row| row["workspace_digest"].as_str().map(str::to_string)))
    }
    fn materialization_markers(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        Ok(db
            .events
            .iter()
            .filter(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && row["event_kind"] == "checkpoint"
                    && row["payload"]["stage"] == "unstarted_plan_workspace_materialized"
                    && uuid_of(&row["payload"], "attempt_id") == Some(attempt_id)
            })
            .map(|row| row["payload"].clone())
            .collect())
    }
    fn plan_direction_busy(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let in_workflow = |row: &Value| uuid_of(row, "workflow_id") == Some(workflow_id);
        let attached = |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(in_workflow);
        Ok(db.tasks.values().any(|row| {
            in_workflow(row)
                && matches!(
                    text(row, "status"),
                    "queued" | "running" | "cancel_requested"
                )
        }) || db
            .actions
            .values()
            .any(|row| in_workflow(row) && matches!(text(row, "status"), "pending" | "leased"))
            || db
                .reviews
                .values()
                .any(|row| attached(row) && matches!(text(row, "status"), "pending" | "checking"))
            || db.publications.values().any(attached)
            || db
                .control_receipts
                .values()
                .any(|row| attached(row) && row["action"] == "cancel")
            || db.events.iter().any(|row| {
                attached(row)
                    && matches!(text(row, "event_kind"), "cancelled" | "cancel_requested")
                    && (row["payload"]["cause"] == "operator_request"
                        || row["payload"]["actor"]["kind"] == "operator")
            }))
    }
    fn unstarted_busy(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let in_workflow = |row: &Value| uuid_of(row, "workflow_id") == Some(workflow_id);
        let attached = |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(in_workflow);
        Ok(db
            .attempt_result_chunks
            .get(&attempt_id)
            .is_some_and(|chunks| !chunks.is_empty())
            || db.events.iter().any(|row| {
                uuid_of(row, "task_id") == Some(task_id)
                    && row["event_kind"] == "checkpoint"
                    && row["payload"]["stage"] != "unstarted_plan_workspace_materialized"
            })
            || db.tasks.values().any(|row| {
                in_workflow(row)
                    && matches!(
                        text(row, "status"),
                        "queued" | "running" | "cancel_requested"
                    )
            })
            || db
                .actions
                .values()
                .any(|row| in_workflow(row) && matches!(text(row, "status"), "pending" | "leased"))
            || db
                .control_receipts
                .values()
                .any(|row| attached(row) && row["action"] == "cancel")
            || db.events.iter().any(|row| {
                attached(row)
                    && matches!(text(row, "event_kind"), "cancelled" | "cancel_requested")
                    && (row["payload"]["cause"] == "operator_request"
                        || row["payload"]["actor"]["kind"] == "operator")
            }))
    }
    fn continuation_busy(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let matches = |row: &Value| uuid_of(row, "workflow_id") == Some(workflow_id);
        let attached = |row: &Value| db.tasks.get(text(row, "task_id")).is_some_and(matches);
        Ok(db
            .actions
            .values()
            .any(|row| matches(row) && matches!(text(row, "status"), "pending" | "leased"))
            || db.reviews.values().any(|row| {
                attached(row)
                    && matches!(
                        text(row, "status"),
                        "pending" | "checking" | "retry_infrastructure"
                    )
            })
            || db.publications.values().any(attached))
    }
    fn plan_source_present(&mut self) -> Result<bool, WorkError> {
        unimplemented!("saga harness: WorkflowTx::plan_source_present not yet live")
    }
    fn plan_lineage_busy(
        &mut self,
        _workflow_id: Uuid,
        _task_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        unimplemented!("saga harness: WorkflowTx::plan_lineage_busy not yet live")
    }
    fn cancel_receipt_exists(
        &mut self,
        project: &str,
        task_ids: &[Uuid],
    ) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.control_receipts.values().any(|row| {
            text(row, "project_alias") == project
                && task_ids
                    .iter()
                    .any(|id| text(row, "task_id") == id.to_string())
                && (text(row, "action") == "cancel"
                    || row["receipt_json"]["status"].as_str() == Some("cancelled"))
        }))
    }
    fn verified_local_reviews(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<Vec<Uuid>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::verified_local_reviews not yet live")
    }
    fn postfix_event_state(
        &mut self,
        _project: &str,
        _workflow_id: Uuid,
        _event_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        unimplemented!("saga harness: WorkflowTx::postfix_event_state not yet live")
    }
}

/// The factory the WorkflowStoreFactory consumes: runs each
/// service body in a fresh SagaTx over the shared store.
pub struct SagaTxFactory {
    pub db: SharedDb,
}

impl WorkflowTxFactory for SagaTxFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let snapshot = self.db.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let scope = self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .next_scope();
        let mut tx = SagaTx::new(self.db.clone(), scope);
        match body(&mut tx) {
            Ok(value) => Ok(value),
            Err(err) => {
                *self.db.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
                Err(err)
            }
        }
    }

    fn native_timeout_candidates(
        &self,
        _retry_events: bool,
        _native_digests: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        // Candidate = an implement task in needs_reconcile or
        // failed whose latest attempt stopped at its deadline
        // and holds a reconciliation receipt at the task's
        // current revision. (The SQL scan also filters by the
        // native policy digests; harness seeds are native by
        // construction.)
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        for task in db.tasks.values() {
            if text(task, "mode") != "implement"
                || !matches!(text(task, "status"), "needs_reconcile" | "failed")
            {
                continue;
            }
            let Some(attempt_id) = uuid_of(task, "latest_attempt_id") else {
                continue;
            };
            let attempt = db.attempts.values().find(|row| {
                text(row, "task_id") == text(task, "id")
                    && (uuid_of(row, "id") == Some(attempt_id)
                        || uuid_of(row, "attempt_id") == Some(attempt_id))
            });
            let Some(attempt) = attempt else { continue };
            if text(attempt, "phase") != "stopped" || text(attempt, "deadline_at").is_empty() {
                continue;
            }
            let receipt = db.receipts.values().find(|row| {
                text(row, "task_id") == text(task, "id")
                    && uuid_of(row, "attempt_id") == Some(attempt_id)
                    && number(row, "task_revision") == number(task, "revision")
            });
            let Some(receipt) = receipt else { continue };
            out.push(json!({
                "id": text(task, "id"),
                "project_alias": text(task, "project_alias"),
                "revision": number(task, "revision").unwrap_or(0),
                "receipt_id": text(receipt, "id"),
                "attempt_id": attempt_id.to_string(),
            }));
        }
        Ok(out)
    }
    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(lock_db(&self.db).peer_verdict_scan.clone())
    }
    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn handoff_candidates(
        &self,
        profiles: &[String],
        position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(self.handoff_scan(profiles, position))
    }
    fn handoff_available(&self) -> Result<bool, WorkError> {
        Ok(lock_db(&self.db).handoff_schema)
    }
    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        let mut rows: Vec<_> =
            db.workflow_reviews
                .values()
                .filter(|review| {
                    review["status"] == "escalated"
                        && !review["target_json"].is_null()
                        && db
                            .workflows
                            .get(text(review, "workflow_id"))
                            .is_some_and(|workflow| {
                                workflow["phase"] == "escalated"
                                    && workflow["enabled"] == false
                                    && workflow["escalation_reason"]
                                        == forge_work::superseding_review::SUPERSEDING_LEGACY_REASON
                                    && workflow["owner_id"] == review["owner_id"]
                                    && workflow["project_alias"] == review["project_alias"]
                            })
                        && !db.workflow_reviews.values().any(|other| {
                            other["supersedes_review_id"] == review["workflow_review_id"]
                        })
                })
                .collect();
        rows.sort_by_key(|row| (text(row, "updated_at"), text(row, "workflow_review_id")));
        Ok(rows
            .into_iter()
            .take(16)
            .map(|row| {
                json!({
                    "workflow_review_id": row["workflow_review_id"],
                    "project_alias": row["project_alias"],
                })
            })
            .collect())
    }
    fn feedback_recovery_candidates(&self, summaries: &[String]) -> Result<Vec<Value>, WorkError> {
        let db = lock_db(&self.db);
        let mut candidates = Vec::new();
        for task in db.tasks.values().filter(|row| {
            row["owner_id"] == "owner"
                && row["workflow_required"] == true
                && row["mode"] == "implement"
                && row["status"] == "needs_reconcile"
                && !row["feedback_id"].is_null()
        }) {
            let Some(workflow) = db.workflows.get(text(task, "workflow_id")) else {
                continue;
            };
            if !matches!(
                text(workflow, "phase"),
                "implement" | "repair" | "escalated"
            ) || workflow["project_alias"] != task["project_alias"]
                || workflow["owner_id"] != task["owner_id"]
            {
                continue;
            }
            let Some(attempt) = db.attempts.get(text(task, "latest_attempt_id")) else {
                continue;
            };
            if attempt["task_id"] != task["id"]
                || attempt["outcome"] != "needs_reconcile"
                || attempt["phase"] != "stopped"
                || attempt["reservation_active"] != false
                || !attempt["lease_expires_at"].is_null()
                || !attempt["result_sha256"].is_null()
                || !summaries
                    .iter()
                    .any(|summary| attempt["summary"] == *summary)
            {
                continue;
            }
            for receipt in db.receipts.values().filter(|row| {
                row["project_alias"] == task["project_alias"]
                    && row["owner_id"] == task["owner_id"]
                    && row["task_id"] == task["id"]
                    && row["task_revision"] == task["revision"]
                    && row["attempt_id"] == attempt["attempt_id"]
            }) {
                candidates.push((
                    text(receipt, "created_at"),
                    json!({
                        "project_alias": task["project_alias"], "id": task["id"],
                        "revision": task["revision"], "receipt_id": receipt["receipt_id"],
                        "attempt_id": attempt["attempt_id"],
                    }),
                ));
            }
        }
        candidates.sort_by(|left, right| right.0.cmp(left.0));
        Ok(candidates
            .into_iter()
            .take(64)
            .map(|(_, row)| row)
            .collect())
    }
}

// -- The external-agent transaction over the same store -----
// ExternalTx is the muse-db / external-workflow port
// (external_workflow.rs + external_step.rs). Same discipline:
// generic row ops live, the rest stubbed until a scenario
// promotes them.

pub struct ExternalSagaTx {
    pub db: SharedDb,
    _scope: u64,
    savepoints: Vec<(String, SagaDb)>,
}

impl ExternalSagaTx {
    pub fn new(db: SharedDb, scope: u64) -> Self {
        ExternalSagaTx {
            db,
            _scope: scope,
            savepoints: Vec::new(),
        }
    }
}

impl RetryEvents for ExternalSagaTx {
    fn observe_failure(
        &mut self,
        _scope: &RetryScope,
        _kind: &str,
        _key: &str,
        _summary: &str,
        _causes: &[String],
        _digest: &str,
        _proofs: &[String],
    ) -> Result<Value, WorkError> {
        unimplemented!("saga harness: ExternalTx RetryEvents::observe_failure not yet live")
    }
    fn reserve(&mut self, _event_id: Uuid, _action_key: &str) -> Result<Value, WorkError> {
        unimplemented!("saga harness: ExternalTx RetryEvents::reserve not yet live")
    }
    fn resolve_verified(
        &mut self,
        scope: &RetryScope,
        kind: &str,
        _source_id: &str,
        _digest: &str,
        phase_id: Option<&str>,
    ) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap();
        let mut resolved = Value::Null;
        for row in db.retry_events.values_mut() {
            if text(row, "owner_id") == scope.owner_id
                && text(row, "project_alias") == scope.project_alias
                && text(row, "scope_kind") == scope.scope_kind
                && text(row, "scope_id") == scope.scope_id.to_string()
                && text(row, "kind") == kind
                && phase_id.is_none_or(|phase| text(row, "phase_id") == phase)
                && matches!(text(row, "status"), "open" | "exhausted")
            {
                row["status"] = json!("resolved");
                resolved = row.clone();
            }
        }
        Ok(resolved)
    }
    fn resolve_open_scope(&mut self, scope: &RetryScope) -> Result<i64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut count = 0_i64;
        for row in db.retry_events.values_mut() {
            if text(row, "owner_id") == scope.owner_id
                && text(row, "project_alias") == scope.project_alias
                && text(row, "scope_kind") == scope.scope_kind
                && text(row, "scope_id") == scope.scope_id.to_string()
                && text(row, "status") == "open"
            {
                row["status"] = json!("resolved");
                count += 1;
            }
        }
        Ok(count)
    }
    fn adopt_legacy(
        &mut self,
        _event_id: Uuid,
        _revision: i64,
        _summary: &str,
        _digest: &str,
    ) -> Result<Value, WorkError> {
        unimplemented!("saga harness: ExternalTx RetryEvents::adopt_legacy not yet live")
    }
    fn bind_review(
        &mut self,
        _event_id: Uuid,
        _review_id: Uuid,
        _digest: &str,
    ) -> Result<(), WorkError> {
        unimplemented!("saga harness: ExternalTx RetryEvents::bind_review not yet live")
    }
    fn get(&mut self, _event_id: Uuid) -> Result<Value, WorkError> {
        unimplemented!("saga harness: ExternalTx RetryEvents::get not yet live")
    }
    fn project(&mut self, scope: &RetryScope) -> Result<Option<Value>, WorkError> {
        SagaTx::new(self.db.clone(), self._scope).project(scope)
    }
}

impl ExternalTx for ExternalSagaTx {
    fn owner(&self) -> &str {
        "saga-harness"
    }
    fn savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        push_savepoint(&mut self.savepoints, &self.db, name);
        Ok(())
    }
    fn rollback_to_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        rollback_savepoint(&mut self.savepoints, &self.db, name)
    }
    fn release_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        release_savepoint(&mut self.savepoints, name)
    }
    fn notify_jobs(&mut self) -> Result<(), WorkError> {
        lock_db(&self.db).job_notifications += 1;
        Ok(())
    }
    fn notify_delivery(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn clock_now(&mut self) -> Result<i128, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.clock += 1;
        Ok(1_700_000_000_000i128 + db.clock)
    }
    fn insert_event(
        &mut self,
        project: &str,
        task_id: Uuid,
        kind: &str,
        payload: Value,
        actor: &Actor,
        cause: Option<&str>,
        cause_detail: Option<&str>,
        first: bool,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        record_event(
            &mut db,
            project,
            task_id,
            kind,
            payload,
            actor,
            cause,
            cause_detail,
            first,
        );
        Ok(())
    }
    fn lock_task_row(&mut self, project: &str, task_id: Uuid) -> Result<bool, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(&task_id.to_string())
            .map(|t| {
                t["project_alias"].as_str() == Some(project)
                    || t["project"].as_str() == Some(project)
            })
            .unwrap_or(false))
    }
    fn scope_enabled(
        &mut self,
        project: &str,
        profile: &str,
        active: bool,
    ) -> Result<bool, WorkError> {
        let _ = (project, active);
        Ok(!self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .scope_disabled
            .iter()
            .any(|p| p == profile))
    }
    fn enqueue(&mut self, project: &str, task_id: Uuid) -> Result<Uuid, WorkError> {
        let id = Uuid::new_v4();
        self.db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .assignments
            .insert(
                id.to_string(),
                json!({
                    "id": id.to_string(), "project_alias": project,
                    "task_id": task_id.to_string(), "status": "queued",
                }),
            );
        Ok(id)
    }
    fn catalogue(&mut self) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn reconcile_external(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn artifact_by_task(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let _ = project;
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .ext_artifacts
            .get(&task_id.to_string())
            .cloned())
    }
    fn enqueue_v2(&mut self, project: &str, task_id: Uuid) -> Result<Uuid, WorkError> {
        let id = Uuid::new_v4();
        self.db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .assignments
            .insert(
                id.to_string(),
                json!({
                    "id": id.to_string(), "project_alias": project,
                    "task_id": task_id.to_string(), "status": "queued", "version": 2,
                }),
            );
        Ok(id)
    }
    fn insert_context(
        &mut self,
        assignment_id: Uuid,
        content: &str,
        sha256: &str,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.assignments.get_mut(&assignment_id.to_string()) {
            Some(a) => {
                a["context"] = json!(content);
                a["context_sha256"] = json!(sha256);
                Ok(())
            }
            None => Err(WorkError::store("assignment vanished")),
        }
    }
    fn workflow_for_task(
        &mut self,
        _project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let wf_id = db
            .workflow_tasks
            .iter()
            .find(|l| l["task_id"] == json!(task_id.to_string()))
            .map(|l| l["workflow_id"].as_str().unwrap_or("").to_string())
            .or_else(|| {
                db.workflows
                    .values()
                    .find(|w| {
                        w["root_task_id"] == json!(task_id.to_string())
                            || w["active_task_id"] == json!(task_id.to_string())
                    })
                    .map(|w| w["workflow_id"].as_str().unwrap_or("").to_string())
            });
        Ok(wf_id.and_then(|id| db.workflows.get(&id).cloned()))
    }
    fn workflow_author_for_task(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<String>, WorkError> {
        Ok(self
            .workflow_for_task(project, task_id)?
            .map(|w| w["author_profile"].as_str().unwrap_or("").to_string()))
    }
    fn workflow_by_identity(
        &mut self,
        _project: &str,
        workflow_id: Uuid,
        root_task_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflows
            .get(&workflow_id.to_string())
            .cloned()
            .filter(|w| w["root_task_id"] == json!(root_task_id.to_string())))
    }
    fn workflow_by_join(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        self.workflow_for_task(project, task_id)
    }
    fn create_workflow(&mut self, row: &Value) -> Result<(Value, bool), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = db
            .workflows
            .values()
            .find(|w| {
                w["root_task_id"] == row["root_task_id"]
                    && w["project_alias"] == row["project_alias"]
            })
            .cloned()
        {
            return Ok((existing, false));
        }
        let mut row = row.clone();
        let id = row["workflow_id"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        row["workflow_id"] = json!(id);
        row["id"] = json!(id);
        row["revision"] = json!(1);
        db.workflows.insert(id, row.clone());
        Ok((row, true))
    }
    fn save_workflow(&mut self, w: &Value) -> Result<Option<i64>, WorkError> {
        let id = w["workflow_id"].as_str().unwrap_or("").to_string();
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        if db.external_save_failure {
            return Err(WorkError::store("workflow fixture write failed"));
        }
        match db.workflows.get_mut(&id) {
            Some(existing) => {
                let revision = existing["revision"].as_i64().unwrap_or(0) + 1;
                let mut w = w.clone();
                w["revision"] = json!(revision);
                *existing = w;
                Ok(Some(revision))
            }
            None => Ok(None),
        }
    }
    fn update_workflow_state(
        &mut self,
        workflow_id: Uuid,
        state: &Value,
        revision: Option<i64>,
    ) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.workflows.get_mut(&workflow_id.to_string()) {
            Some(w) => {
                w["state"] = state.clone();
                if let Some(r) = revision {
                    w["revision"] = json!(r);
                }
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn insert_workflow_task(
        &mut self,
        project: &str,
        task_id: Uuid,
        workflow_id: Uuid,
        role: &str,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflow_tasks.push(json!({
            "project_alias": project, "task_id": task_id.to_string(),
            "workflow_id": workflow_id.to_string(), "role": role,
        }));
        if let Some(t) = db.tasks.get_mut(&task_id.to_string()) {
            t["workflow_id"] = json!(workflow_id.to_string());
        }
        Ok(())
    }
    fn related_task(
        &mut self,
        _project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<bool, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflow_tasks
            .iter()
            .any(|l| {
                l["workflow_id"] == json!(workflow_id.to_string())
                    && l["task_id"] == json!(task_id.to_string())
            }))
    }
    fn leased_workflows(&mut self, projects: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflows
            .values()
            .filter(|w| {
                projects
                    .iter()
                    .any(|p| p == w["project_alias"].as_str().unwrap_or(""))
                    && !matches!(
                        w["phase"].as_str(),
                        Some("completed") | Some("escalated") | Some("cancelled")
                    )
            })
            .cloned()
            .collect())
    }
    fn discover_tasks(
        &mut self,
        project: &str,
        author_profile: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .tasks
            .values()
            .filter(|t| {
                (t["project_alias"].as_str() == Some(project))
                    && t["agent_profile"].as_str() == Some(author_profile)
                    && t["mode"].as_str() == Some("plan")
                    && t["status"].as_str() == Some("queued")
                    && t["latest_attempt_id"].is_null()
                    && !db.workflow_tasks.iter().any(|l| l["task_id"] == t["id"])
            })
            .cloned()
            .collect())
    }
    fn task_row(
        &mut self,
        project: &str,
        task_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .get(&task_id.to_string())
            .cloned()
            .filter(|t| {
                t["project_alias"].as_str() == Some(project)
                    || t["project"].as_str() == Some(project)
            }))
    }
    fn update_task_row(
        &mut self,
        project: &str,
        task_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        // The SQL port interprets {"$now": true} and
        // {"$incr": n} directives in the set; mirror that.
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let Some(row) = db.tasks.get_mut(&task_id.to_string()) else {
            return Ok(0);
        };
        if text(row, "project_alias") != project {
            return Ok(0);
        }
        if let Some(set) = set.as_object() {
            for (key, value) in set {
                if let Some(incr) = value.get("$incr").and_then(Value::as_i64) {
                    let current = row.get(key).and_then(Value::as_i64).unwrap_or(0);
                    row[key] = json!(current + incr);
                } else if value.get("$now").and_then(Value::as_bool) == Some(true) {
                    row[key] = json!("2026-11-27T02:00:00+00:00");
                } else {
                    row[key] = value.clone();
                }
            }
        }
        Ok(1)
    }
    fn insert_task_row(&mut self, row: &Value) -> Result<(), WorkError> {
        let id = row["id"]
            .as_str()
            .ok_or_else(|| WorkError::rejected(400, "task row has no id"))?
            .to_string();
        self.db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .insert(id, row.clone());
        Ok(())
    }
    fn workflow_tasks_locked(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .workflow_tasks
            .iter()
            .filter(|l| l["workflow_id"] == json!(workflow_id.to_string()))
            .filter_map(|l| db.tasks.get(l["task_id"].as_str().unwrap_or("")).cloned())
            .filter(|t| {
                matches!(
                    t["status"].as_str(),
                    Some(
                        "queued"
                            | "running"
                            | "awaiting_review"
                            | "needs_reconcile"
                            | "blocked_auth"
                            | "blocked_permission"
                            | "quota_blocked"
                    )
                )
            })
            .collect())
    }
    fn task_attempt_active(&mut self, task_id: Uuid) -> Result<bool, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .attempts
            .values()
            .any(|a| {
                a["task_id"] == json!(task_id.to_string())
                    && matches!(
                        a["status"].as_str(),
                        Some("running") | Some("leased") | Some("reserved")
                    )
            }))
    }
    fn attempts_active(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let task_ids: Vec<String> = db
            .workflow_tasks
            .iter()
            .filter(|l| l["workflow_id"] == json!(workflow_id.to_string()))
            .map(|l| l["task_id"].as_str().unwrap_or("").to_string())
            .collect();
        Ok(db.attempts.values().any(|a| {
            task_ids
                .iter()
                .any(|t| t == a["task_id"].as_str().unwrap_or(""))
                && matches!(
                    a["status"].as_str(),
                    Some("running") | Some("leased") | Some("reserved")
                )
        }))
    }
    fn actions_active(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .actions
            .values()
            .any(|a| {
                a["workflow_id"] == json!(workflow_id.to_string())
                    && matches!(a["status"].as_str(), Some("pending") | Some("leased"))
            }))
    }
    fn tasks_active(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .workflow_tasks
            .iter()
            .filter(|l| l["workflow_id"] == json!(workflow_id.to_string()))
            .filter_map(|l| db.tasks.get(l["task_id"].as_str().unwrap_or("")))
            .any(|t| {
                matches!(
                    t["status"].as_str(),
                    Some("queued") | Some("running") | Some("cancel_requested")
                )
            }))
    }
    fn any_active(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.tasks_active(workflow_id)?
            || self.actions_active(workflow_id)?
            || self.attempts_active(workflow_id)?)
    }
    fn cancel_receipt_exists(&mut self, task_ids: &[Uuid]) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db.control_receipts.values().any(|row| {
            task_ids
                .iter()
                .any(|id| text(row, "task_id") == id.to_string())
                && (text(row, "action") == "cancel"
                    || row["receipt_json"]["status"].as_str() == Some("cancelled"))
        }))
    }
    fn control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .control_receipts
            .get(&format!("{project}:{task_id}:{idempotency_key}"))
            .cloned())
    }
    fn insert_control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        action: &str,
        idempotency_key: &str,
        intent_digest: &str,
        base_revision: i64,
        result_revision: i64,
        receipt: &Value,
    ) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        db.control_receipts.insert(
            format!("{project}:{task_id}:{idempotency_key}"),
            json!({
                "project_alias": project,
                "task_id": task_id.to_string(),
                "action": action,
                "idempotency_key": idempotency_key,
                "intent_digest": intent_digest,
                "base_revision": base_revision,
                "result_revision": result_revision,
                "receipt_json": receipt,
            }),
        );
        Ok(())
    }
    fn insert_review_row(&mut self, row: &Value) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut row = row.clone();
        let key = row["review_id"].as_str().unwrap_or_default().to_string();
        row["id"] = json!(key);
        if row["status"].is_null() {
            row["status"] = json!("reviewing");
        }
        db.reviews.insert(key, row);
        Ok(())
    }
    fn review_row(&mut self, review_id: Uuid, _lock: LockMode) -> Result<Option<Value>, WorkError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reviews
            .get(&review_id.to_string())
            .cloned())
    }
    fn update_review_row(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        match db.reviews.get_mut(&review_id.to_string()) {
            Some(row) => {
                apply_set(row, set);
                Ok(1)
            }
            None => Ok(0),
        }
    }
    fn reviewing_reviewer_task(&mut self, workflow_id: Uuid) -> Result<Option<Uuid>, WorkError> {
        let db = self.db.lock().unwrap();
        Ok(db
            .reviews
            .values()
            .filter(|row| {
                row["workflow_id"] == workflow_id.to_string() && row["status"] == "reviewing"
            })
            .max_by_key(|row| text(row, "created_at"))
            .and_then(|row| text(row, "reviewer_task_id").parse().ok()))
    }
    fn action_by_key(
        &mut self,
        workflow_id: Uuid,
        kind: &str,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .actions
            .values()
            .find(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && text(row, "kind") == kind
                    && text(row, "source_key") == source_key
            })
            .cloned())
    }
    fn expire_action(&mut self, _action_id: Uuid) -> Result<Option<Value>, WorkError> {
        // Seeded actions carry no lease deadline, so nothing
        // expires in the harness.
        Ok(None)
    }
    fn action_row(
        &mut self,
        workflow_id: Uuid,
        action_id: Uuid,
        _for_share: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(lock_db(&self.db)
            .actions
            .get(&action_id.to_string())
            .filter(|row| uuid_of(row, "workflow_id") == Some(workflow_id))
            .cloned())
    }
    fn insert_action_row(&mut self, row: &Value) -> Result<Value, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut row = row.clone();
        let key = row["action_id"].as_str().unwrap_or_default().to_string();
        row["id"] = json!(key);
        if row["status"].is_null() {
            row["status"] = json!("queued");
        }
        db.actions.insert(key, row.clone());
        Ok(row)
    }
    fn verify_actions(&mut self, workflow_id: Uuid) -> Result<Vec<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .actions
            .values()
            .filter(|row| {
                text(row, "workflow_id") == workflow_id.to_string()
                    && matches!(text(row, "status"), "pending" | "leased")
            })
            .cloned()
            .collect())
    }
    fn fail_open_actions(&mut self, workflow_id: Uuid, failure: &Value) -> Result<u64, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut count = 0_u64;
        for row in db.actions.values_mut() {
            if text(row, "workflow_id") == workflow_id.to_string()
                && matches!(text(row, "status"), "pending" | "leased")
            {
                row["status"] = failure["status"].clone();
                row["finish_receipt"] = failure.clone();
                count += 1;
            }
        }
        Ok(count)
    }
    fn native_attempt(
        &mut self,
        _project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        revision: i64,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .attempts
            .values()
            .find(|row| {
                text(row, "task_id") == task_id.to_string()
                    && (uuid_of(row, "id") == Some(attempt_id)
                        || uuid_of(row, "attempt_id") == Some(attempt_id))
                    && number(row, "task_revision") == Some(revision)
            })
            .cloned())
    }
    fn result_chunks(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<String>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .attempts
            .values()
            .find(|row| {
                uuid_of(row, "id") == Some(attempt_id)
                    || uuid_of(row, "attempt_id") == Some(attempt_id)
            })
            .and_then(|row| row["chunks"].as_array().cloned())
            .map(|chunks| {
                chunks
                    .iter()
                    .filter_map(|chunk| chunk.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
    fn failed_attempt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        revision: i64,
        outcome: &str,
        summary: &str,
    ) -> Result<Option<Value>, WorkError> {
        let db = lock_db(&self.db);
        let Some(attempt) = db.attempts.get(&attempt_id.to_string()).filter(|row| {
            uuid_of(row, "task_id") == Some(task_id)
                && row["project_alias"] == project
                && row["phase"] == "stopped"
                && row["reservation_active"] == false
                && row["lease_expires_at"].is_null()
                && !row["published_at"].is_null()
                && row["outcome"] == outcome
                && row["summary"] == summary
                && ["result_sha256", "result_byte_count", "result_chunk_count"]
                    .iter()
                    .all(|key| row[*key].is_null())
                && row["chunks"].as_array().is_none_or(Vec::is_empty)
        }) else {
            return Ok(None);
        };
        Ok(db
            .receipts
            .values()
            .filter(|row| {
                row["owner_id"] == attempt["owner_id"]
                    && row["project_alias"] == project
                    && uuid_of(row, "task_id") == Some(task_id)
                    && uuid_of(row, "attempt_id") == Some(attempt_id)
                    && number(row, "task_revision") == Some(revision)
            })
            .max_by(|left, right| text(left, "created_at").cmp(text(right, "created_at")))
            .map(|row| {
                json!({
                    "attempt_id": attempt["attempt_id"], "unit_name": attempt["unit_name"],
                    "receipt_id": row["receipt_id"], "stop_proof": row["stop_proof"],
                })
            }))
    }
    fn reconciliation_by(
        &mut self,
        _project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .receipts
            .get(&receipt_id.to_string())
            .filter(|row| {
                text(row, "task_id") == task_id.to_string()
                    && text(row, "attempt_id") == attempt_id.to_string()
            })
            .cloned())
    }
    fn attempt_unit_name(&mut self, attempt_id: Uuid) -> Result<Option<String>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .attempts
            .values()
            .find(|row| {
                uuid_of(row, "id") == Some(attempt_id)
                    || uuid_of(row, "attempt_id") == Some(attempt_id)
            })
            .and_then(|row| row["unit_name"].as_str().map(str::to_string)))
    }
    fn existing_override(&mut self, workflow_id: Uuid) -> Result<Option<Value>, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok(db
            .plan_overrides
            .values()
            .find(|row| text(row, "workflow_id") == workflow_id.to_string())
            .cloned())
    }
    fn insert_plan_override(&mut self, row: &Value) -> Result<(), WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let key = row["override_id"].as_str().unwrap_or_default().to_string();
        db.plan_overrides.insert(key, row.clone());
        Ok(())
    }
}

pub struct ExternalSagaTxFactory {
    pub db: SharedDb,
}

impl ExternalTxFactory for ExternalSagaTxFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn ExternalTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let snapshot = self.db.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let scope = self
            .db
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .next_scope();
        let mut tx = ExternalSagaTx::new(self.db.clone(), scope);
        match body(&mut tx) {
            Ok(value) => Ok(value),
            Err(err) => {
                *self.db.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
                Err(err)
            }
        }
    }
}
