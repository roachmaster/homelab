//! Admits repair and publication retry work under the current review policy.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use super::review_retry::append_review_retry;
use crate::work_common::{col, intent_digest, run_tx, work_err};
use crate::work_control::{control_record, control_task};
use crate::work_control_policy::ensure_review_policy;
use crate::work_rows::{outcome_for, pinned_recipe_for};
use crate::work_store::PgWorkStore;

pub(super) fn findings_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

pub(super) fn open_findings(findings: &Value) -> Vec<Value> {
    findings
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|entry| {
                    entry
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("open")
                        == "open"
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn owner_correction(note: &str) -> Value {
    serde_json::json!([{
        "finding_id": "owner-correction",
        "category": "source",
        "summary": note,
    }])
}

/// The recipe gate shared by repair paths: the request's digest
/// must pin an implement-mode document (Python additionally checks
/// the native policy match against catalog data - the host's
/// resolution concern, documented).
pub(super) fn repair_recipe(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    project_alias: &str,
    digest: Option<&str>,
) -> Result<(Value, String), forge_work::WorkError> {
    let unavailable = || forge_work::WorkError::rejected(503, "unavailable");
    let digest = digest.ok_or_else(unavailable)?;
    let document = pinned_recipe_for(tx, store, project_alias, digest)?.ok_or_else(unavailable)?;
    if document.get("mode").and_then(Value::as_str) != Some("implement") {
        return Err(unavailable());
    }
    Ok((document, digest.to_string()))
}

/// WorkDecisionPort::repair, ported from WorkStore.repair: opens a
/// repair round on a completed implement task - through the
/// candidate's existing review when it carries a workspace digest,
/// or by authoring a source review against the reconciled attempt
/// when it does not. The temporary re-pin is restored before the
/// record commits (parent completion and original recipe are
/// immutable history).
pub(crate) fn repair(
    store: &PgWorkStore,
    request: &forge_work::decision_requests::RepairRequest,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    if request.candidate_commit.len() != 40
        || !request
            .candidate_commit
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || request.note.len() > 2048
    {
        return Err(forge_work::WorkError::rejected(400, "invalid_request"));
    }
    let intent = forge_work::control_replay::repair(request).intent_digest;
    run_tx(store, |tx| {
        let task = control_task(
            tx,
            store,
            crate::work_control::ControlRequest {
                project_alias: &request.project_alias,
                task_id: request.task_id,
                expected_revision: request.expected_revision,
                key: &request.idempotency_key,
                action: "repair",
                intent: &intent,
            },
        )?;
        if let Some(replay) = &task.replay {
            let revision = replay
                .get("revision")
                .and_then(Value::as_i64)
                .unwrap_or(request.expected_revision + 1);
            return outcome_for(
                tx,
                &store.owner,
                &request.project_alias,
                request.task_id,
                revision,
                true,
            )
            .map(|outcome| outcome.with_recorded_receipt(replay.clone()));
        }
        let not_reviewable = || forge_work::WorkError::rejected(409, "not_reviewable");
        if task.workflow_required || task.status != "completed" || task.mode != "implement" {
            return Err(not_reviewable());
        }
        let (recipe_document, recipe_digest) = repair_recipe(
            tx,
            store,
            &request.project_alias,
            request.recipe_digest.as_deref(),
        )?;
        let review_params: &[&(dyn ToSql + Sync)] = &[
            &store.owner,
            &request.project_alias,
            &request.task_id,
            &request.candidate_commit,
        ];
        let reviews = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND candidate_commit=$4 ORDER BY review_no DESC LIMIT 1 FOR UPDATE",
                review_params,
            )
            .map_err(work_err)?;
        let usable = reviews.first().and_then(|review| {
            review
                .try_get::<_, Value>("verification")
                .ok()
                .and_then(|verification| {
                    verification
                        .get("candidate_workspace_digest")
                        .and_then(Value::as_str)
                        .map(|digest| !digest.is_empty())
                })
        }) == Some(true);
        if usable {
            let review = reviews.first().expect("usable review");
            let review_id: Uuid = review
                .try_get("review_id")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            let review_findings: Value = review
                .try_get("findings")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            let findings = if !findings_empty(&request.findings) {
                request.findings.clone()
            } else {
                let open = open_findings(&review_findings);
                if open.is_empty() {
                    if request.note.trim().is_empty() {
                        return Err(forge_work::WorkError::rejected(400, "invalid_request"));
                    }
                    owner_correction(&request.note)
                } else {
                    Value::Array(open)
                }
            };
            // Capture the original pin before the temporary re-pin.
            let pin_params: &[&(dyn ToSql + Sync)] =
                &[&store.owner, &request.project_alias, &request.task_id];
            let pins = tx
                .query_rows(
                    "SELECT agent_profile, pinned_recipe, recipe_digest FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
                    pin_params,
                )
                .map_err(work_err)?;
            let pin = pins
                .first()
                .ok_or_else(|| forge_work::WorkError::not_found("task"))?;
            let original_profile: String = pin
                .try_get("agent_profile")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            let original_recipe: Value = pin
                .try_get("pinned_recipe")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            let original_digest: String = pin
                .try_get("recipe_digest")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            let set_pin = |tx: &mut crate::tx::Tx<'_, '_>,
                           profile: &str,
                           document: &Value,
                           digest: &str|
             -> Result<(), forge_work::WorkError> {
                let params: &[&(dyn ToSql + Sync)] = &[
                    &profile,
                    document,
                    &digest,
                    &store.owner,
                    &request.project_alias,
                    &request.task_id,
                ];
                tx.execute_count(
                    "UPDATE forge_agent.coding_tasks SET agent_profile=$1, pinned_recipe=$2, recipe_digest=$3 WHERE owner_id=$4 AND project_alias=$5 AND id=$6",
                    params,
                )
                .map_err(work_err)?;
                Ok(())
            };
            set_pin(tx, &request.agent_profile, &recipe_document, &recipe_digest)?;
            let feedback_params: &[&(dyn ToSql + Sync)] =
                &[&review_id, &request.task_id, &request.note, &findings];
            let feedback = tx
                .query_rows(
                    "SELECT forge_agent.coding_make_feedback($1,$2,'repair',$3,$4)::text AS feedback_id",
                    feedback_params,
                )
                .map_err(work_err)?;
            let feedback_id: Uuid = feedback
                .first()
                .and_then(|row| {
                    row.try_get::<_, Option<String>>("feedback_id")
                        .ok()
                        .flatten()
                })
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| forge_work::WorkError::store("make_feedback returned no id"))?;
            let schedule_params: &[&(dyn ToSql + Sync)] = &[&review_id, &feedback_id];
            let scheduled = tx
                .query_rows(
                    "SELECT forge_agent.coding_schedule_repair($1,$2)::text AS repair_task_id",
                    schedule_params,
                )
                .map_err(work_err)?;
            let child: String = scheduled
                .first()
                .and_then(|row| {
                    row.try_get::<_, Option<String>>("repair_task_id")
                        .ok()
                        .flatten()
                })
                .ok_or_else(|| forge_work::WorkError::store("schedule_repair returned no id"))?;
            set_pin(tx, &original_profile, &original_recipe, &original_digest)?;
            let result = serde_json::json!({
                "project_alias": request.project_alias,
                "task_id": request.task_id.to_string(),
                "base_revision": request.expected_revision,
                "revision": request.expected_revision + 1,
                "status": "completed",
                "repair_task_id": child,
            });
            control_record(
                tx,
                store,
                &task,
                request.expected_revision,
                &request.idempotency_key,
                "repair",
                &intent,
                &result,
                &request.actor,
            )?;
            return outcome_for(
                tx,
                &store.owner,
                &request.project_alias,
                request.task_id,
                request.expected_revision + 1,
                false,
            )
            .map(|outcome| outcome.with_recorded_receipt(result.clone()));
        }
        // Source-review path: no usable review for the candidate.
        let findings = if !findings_empty(&request.findings) {
            request.findings.clone()
        } else if request.note.trim().is_empty() {
            return Err(forge_work::WorkError::rejected(400, "invalid_request"));
        } else {
            owner_correction(&request.note)
        };
        let reconcile_required = || forge_work::WorkError::rejected(409, "reconcile_required");
        let pending_params: &[&(dyn ToSql + Sync)] =
            &[&store.owner, &request.project_alias, &request.task_id];
        let pending = tx
            .query_rows(
                "SELECT 1 FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND phase='source' AND status IN ('pending','checking')",
                pending_params,
            )
            .map_err(work_err)?;
        if !pending.is_empty() {
            return Err(reconcile_required());
        }
        let Some(attempt_id) = task.latest_attempt_id else {
            return Err(reconcile_required());
        };
        let attempt_params: &[&(dyn ToSql + Sync)] = &[
            &store.owner,
            &request.project_alias,
            &request.task_id,
            &attempt_id,
        ];
        let attempts = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4",
                attempt_params,
            )
            .map_err(work_err)?;
        let source = attempts.first().ok_or_else(reconcile_required)?;
        if col::<String>(source, "phase")? != "stopped"
            || col::<bool>(source, "reservation_active")?
            || col::<Option<chrono::DateTime<chrono::Utc>>>(source, "lease_expires_at")?.is_some()
            || col::<Option<String>>(source, "result_sha256")?.is_none()
        {
            return Err(reconcile_required());
        }
        let result_sha: String =
            col::<Option<String>>(source, "result_sha256")?.expect("checked non-null");
        let recs = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 ORDER BY created_at DESC LIMIT 1",
                attempt_params,
            )
            .map_err(work_err)?;
        let reconciled = recs.first().ok_or_else(reconcile_required)?;
        let reconciled_id: Uuid = reconciled
            .try_get("receipt_id")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        let reconciled_workspace: String = reconciled
            .try_get("workspace_digest")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        let publications = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 ORDER BY created_at DESC LIMIT 1",
                pending_params,
            )
            .map_err(work_err)?;
        let (target_publication, source_publication) = match publications.first() {
            Some(prior) => {
                let publication_id: Uuid = prior
                    .try_get("publication_id")
                    .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
                let parent: Option<Uuid> = prior
                    .try_get("parent_publication_id")
                    .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
                (Some(parent.unwrap_or(publication_id)), Some(publication_id))
            }
            None => (None, None),
        };
        ensure_review_policy(tx, store, &request.project_alias, task.root_task_id)?;
        let authorization = serde_json::json!({
            "agent_profile": request.agent_profile,
            "recipe": recipe_document,
            "recipe_digest": recipe_digest,
            "note": request.note,
        });
        let insert_params: &[&(dyn ToSql + Sync)] = &[
            &store.owner,
            &request.project_alias,
            &request.task_id,
            &attempt_id,
            &task.plan_decision_id,
            &reconciled_id,
            &task.base_revision,
            &reconciled_workspace,
            &result_sha,
            &request.expected_revision,
            &store.owner,
            &request.project_alias,
            &request.task_id,
            &request.candidate_commit,
            &request.note,
            &findings,
            &authorization,
            &target_publication,
            &source_publication,
            &store.owner,
            &request.project_alias,
            &task.root_task_id,
        ];
        let inserted = tx
            .query_rows(
                "INSERT INTO forge_agent.coding_reviews(owner_id,project_alias,task_id,attempt_id,plan_decision_id,reconciliation_receipt_id, base_revision,workspace_digest,parent_result_sha256,source_revision,review_no,phase,candidate_commit,summary,findings,owner_decision,target_publication_id,source_publication_id,round) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10, (SELECT coalesce(max(review_no),0)+1 FROM forge_agent.coding_reviews WHERE owner_id=$11 AND project_alias=$12 AND task_id=$13), 'source',$14,$15,$16,$17,$18,$19,coalesce((SELECT repair_rounds FROM forge_agent.coding_review_budget WHERE owner_id=$20 AND project_alias=$21 AND root_task_id=$22),0)) RETURNING review_id",
                insert_params,
            )
            .map_err(work_err)?;
        let source_review_id: Uuid = inserted
            .first()
            .ok_or_else(|| forge_work::WorkError::store("source review insert returned no row"))?
            .try_get("review_id")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        let result = serde_json::json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "base_revision": request.expected_revision,
            "revision": request.expected_revision + 1,
            "status": "completed",
            "repair_task_id": Value::Null,
            "review_id": source_review_id.to_string(),
        });
        control_record(
            tx,
            store,
            &task,
            request.expected_revision,
            &request.idempotency_key,
            "repair",
            &intent,
            &result,
            &request.actor,
        )?;
        outcome_for(
            tx,
            &store.owner,
            &request.project_alias,
            request.task_id,
            request.expected_revision + 1,
            false,
        )
        .map(|outcome| outcome.with_recorded_receipt(result.clone()))
    })
}

/// WorkDecisionPort::publication_retry, ported from
/// WorkStore.publication_retry: a failed publication earns a
/// successor review (append_review_retry) under the control fence.
pub(crate) fn publication_retry(
    store: &PgWorkStore,
    request: &forge_work::decision_requests::PublicationRetryRequest,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    if request.note.len() > 2048 {
        return Err(forge_work::WorkError::rejected(400, "invalid_request"));
    }
    let intent = intent_digest(&serde_json::json!({
        "action": "publication_retry",
        "project_alias": request.project_alias,
        "task_id": request.task_id.to_string(),
        "expected_revision": request.expected_revision,
        "publication_id": request.publication_id.to_string(),
        "candidate_commit": request.candidate_commit,
        "note": request.note,
    }));
    run_tx(store, |tx| {
        let task = control_task(
            tx,
            store,
            crate::work_control::ControlRequest {
                project_alias: &request.project_alias,
                task_id: request.task_id,
                expected_revision: request.expected_revision,
                key: &request.idempotency_key,
                action: "publication_retry",
                intent: &intent,
            },
        )?;
        if let Some(replay) = &task.replay {
            let revision = replay
                .get("revision")
                .and_then(Value::as_i64)
                .unwrap_or(request.expected_revision + 1);
            return outcome_for(
                tx,
                &store.owner,
                &request.project_alias,
                request.task_id,
                revision,
                true,
            )
            .map(|outcome| outcome.with_recorded_receipt(replay.clone()));
        }
        let not_reviewable = || forge_work::WorkError::rejected(409, "not_reviewable");
        if task.workflow_required {
            return Err(not_reviewable());
        }
        let pub_params: &[&(dyn ToSql + Sync)] = &[
            &store.owner,
            &request.project_alias,
            &request.task_id,
            &request.publication_id,
        ];
        let publications = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND publication_id=$4 FOR UPDATE",
                pub_params,
            )
            .map_err(work_err)?;
        let publication = publications.first().ok_or_else(not_reviewable)?;
        let review_id: Option<Uuid> = col(publication, "review_id")?;
        if col::<String>(publication, "status")? != "failed"
            || col::<String>(publication, "commit_sha")? != request.candidate_commit
            || review_id.is_none()
        {
            return Err(not_reviewable());
        }
        let review_id = review_id.expect("checked non-null");
        let review_params: &[&(dyn ToSql + Sync)] = &[&review_id];
        let reviews = tx
            .query_rows(
                "SELECT * FROM forge_agent.coding_reviews WHERE review_id=$1",
                review_params,
            )
            .map_err(work_err)?;
        let review = reviews
            .first()
            .ok_or_else(|| forge_work::WorkError::store("publication review missing"))?;
        let new_review_id = append_review_retry(tx, store, &task, review, &request.note)?;
        let result = serde_json::json!({
            "project_alias": request.project_alias,
            "task_id": request.task_id.to_string(),
            "base_revision": request.expected_revision,
            "revision": request.expected_revision + 1,
            "status": task.status,
            "publication_id": request.publication_id.to_string(),
            "review_id": new_review_id.to_string(),
        });
        control_record(
            tx,
            store,
            &task,
            request.expected_revision,
            &request.idempotency_key,
            "publication_retry",
            &intent,
            &result,
            &request.actor,
        )?;
        outcome_for(
            tx,
            &store.owner,
            &request.project_alias,
            request.task_id,
            request.expected_revision + 1,
            false,
        )
        .map(|outcome| outcome.with_recorded_receipt(result.clone()))
    })
}
