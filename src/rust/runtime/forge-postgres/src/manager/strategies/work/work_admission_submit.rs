//! Admits submissions and protects exact replay identity.

use serde_json::Value;
use uuid::Uuid;

use crate::dao::work_submission::{DefectReference, QueuedTask, SubmissionDao};
use crate::work_common::{
    actor_json, advisory_lock, col, intent_digest, notify, prepare_title, run_tx,
};
use crate::work_control_policy::ensure_review_policy;
use crate::work_rows::{insert_event, outcome_for, pinned_recipe_for};
use crate::work_store::PgWorkStore;

/// The submit intent object (Python's _submit_intent_digest field
/// set): the core fields, task_kind/defect only for a defect task,
/// auto_repair only when true, and the workflow digest only when
/// present.
fn submit_intent(
    request: &forge_work::work_requests::SubmitRequest,
    defect: &Option<Value>,
    digest: Option<&str>,
    policy_id: Option<Uuid>,
) -> Value {
    let mut intent = serde_json::json!({
        "project_alias": request.project_alias,
        "base_revision": request.base_revision,
        "mode": request.mode,
        "agent_profile": request.agent_profile,
        "prompt": request.prompt,
        "acceptance_criteria": request.acceptance_criteria,
    });
    if request.task_kind == "defect" {
        intent["task_kind"] = Value::String(request.task_kind.clone());
        intent["defect"] = defect.clone().unwrap_or(Value::Null);
    }
    if request.auto_repair {
        intent["auto_repair"] = Value::Bool(true);
    }
    if let Some(digest) = digest {
        intent["workflow_policy_digest"] = Value::String(digest.to_string());
    }
    if let Some(policy_id) = policy_id {
        intent["workflow_policy_id"] = Value::String(policy_id.to_string());
    }
    intent
}

fn recorded_submit(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    request: &forge_work::work_requests::SubmitRequest,
    defect: &Option<Value>,
    intent: &str,
) -> Result<Option<forge_work::ControlOutcome>, forge_work::WorkError> {
    let dao = SubmissionDao::new(&store.owner, request);
    if let Some(receipt) = dao.recorded_receipt(tx)? {
        let stored_intent: String = col(&receipt, "intent_digest")?;
        if stored_intent != intent {
            // Fences are submission preconditions, not a different task.
            // Tolerate only the presented/absent/frozen native policy forms.
            let mut digests = vec![None, request.workflow_policy_digest.clone()];
            let mut ids = vec![None, request.workflow_policy_id];
            if let Some((digest, id)) = dao.frozen_policy(tx)? {
                digests.push(Some(digest));
                ids.push(id);
            }
            let replay = digests.iter().any(|digest| {
                ids.iter().any(|id| {
                    stored_intent
                        == intent_digest(&submit_intent(request, defect, digest.as_deref(), *id))
                })
            });
            if !replay {
                return Err(forge_work::WorkError::rejected(409, "idempotency_conflict"));
            }
        }
        let receipt_json: Value = col(&receipt, "receipt_json")?;
        let task_id: Uuid = receipt_json
            .get("task_id")
            .and_then(Value::as_str)
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| forge_work::WorkError::store("submit receipt missing task_id"))?;
        return outcome_for(tx, &store.owner, &request.project_alias, task_id, 1, true)
            .map(|outcome| Some(outcome.with_recorded_receipt(receipt_json.clone())));
    }

    Ok(None)
}

pub(crate) fn submit_replay(
    store: &PgWorkStore,
    request: &forge_work::work_requests::SubmitRequest,
) -> Result<Option<forge_work::ControlOutcome>, forge_work::WorkError> {
    let defect = forge_work::defect::validate_defect(&request.task_kind, request.defect.as_ref())?;
    prepare_title(&request.prompt)?;
    let intent = intent_digest(&submit_intent(
        request,
        &defect,
        request.workflow_policy_digest.as_deref(),
        request.workflow_policy_id,
    ));
    run_tx(store, |tx| {
        advisory_lock(tx, &store.owner, &request.project_alias)?;
        recorded_submit(tx, store, request, &defect, &intent)
    })
}

/// WorkAdmissionPort::submit, ported from WorkStore.submit's core
/// transaction: advisory lock, first-event receipt replay (with the
/// digest-variant tolerance for the workflow fence switch), the
/// pending cap, the workflow merge-head base fence, the task
/// insert, the review policy, the workflow row and identity
/// recording, and the queued event + notify. Private repair admission and
/// lineage binding and external-profile enqueue share this transaction.
pub(crate) fn submit(
    store: &PgWorkStore,
    request: &forge_work::work_requests::SubmitRequest,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    // WorkStore.submit validates the defect document first,
    // before any store work.
    let defect = forge_work::defect::validate_defect(&request.task_kind, request.defect.as_ref())?;
    let title = prepare_title(&request.prompt)?;
    let intent = intent_digest(&submit_intent(
        request,
        &defect,
        request.workflow_policy_digest.as_deref(),
        request.workflow_policy_id,
    ));
    run_tx(store, |tx| {
        advisory_lock(tx, &store.owner, &request.project_alias)?;
        if let Some(outcome) = recorded_submit(tx, store, request, &defect, &intent)? {
            return Ok(outcome);
        }
        let dao = SubmissionDao::new(&store.owner, request);
        if dao.pending_count(tx)? >= store.max_pending {
            return Err(forge_work::WorkError::rejected(503, "queue_full"));
        }
        if let Some(authority) = &request.delivery_admission {
            if !store.delivery_enabled {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
            if !dao.admit_delivery_repair(tx, authority, &intent)? {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
        }
        let trusted_main = if store.delivery_enabled {
            dao.delivery_head(tx)?
        } else {
            None
        };
        if trusted_main
            .as_ref()
            .is_some_and(|head| head != &request.base_revision)
        {
            return Err(forge_work::work_config::rejected_reason(
                409,
                "result_mismatch",
                "base_stale",
            ));
        }
        let is_external = store
            .catalog
            .as_ref()
            .and_then(|config| config.profile(&request.agent_profile))
            .is_some_and(|profile| profile.is_external());
        let native_snapshot = request.workflow_snapshot.as_ref().filter(|_| !is_external);
        if !is_external
            && native_snapshot.is_none()
            && (request.workflow_policy_digest.is_some() || request.workflow_policy_id.is_some())
        {
            return Err(forge_work::WorkError::rejected(503, "unavailable"));
        }
        let has_workflow = native_snapshot.is_some();
        if has_workflow && trusted_main.is_none() {
            if let Some(head) = dao.merged_workflow_head(tx)? {
                if head != request.base_revision {
                    return Err(forge_work::WorkError::rejected(409, "result_mismatch"));
                }
            }
        }
        let recipe_document =
            pinned_recipe_for(tx, store, &request.project_alias, &request.recipe_digest)?
                .ok_or_else(|| forge_work::WorkError::rejected(503, "unavailable"))?;
        // Discovering references resolve within the exact owner/project.
        // Managed external workflows have their own durable workflow table.
        if let Some(defect) = &defect {
            for (field, kind) in [
                ("discovering_task_id", DefectReference::Task),
                ("discovering_workflow_id", DefectReference::NativeWorkflow),
            ] {
                let Some(reference) = defect.get(field).and_then(Value::as_str) else {
                    continue;
                };
                let reference_id: Uuid = reference.parse().map_err(|_| {
                    forge_work::work_config::rejected_reason(
                        400,
                        "invalid_request",
                        &format!("defect.{field}"),
                    )
                })?;
                let found = dao.defect_reference_exists(tx, kind, reference_id)?;
                let external_found = !found
                    && matches!(kind, DefectReference::NativeWorkflow)
                    && store.catalog.as_ref().is_some_and(|config| {
                        config.external_workflow(&request.project_alias).is_some()
                    })
                    && dao.defect_reference_exists(
                        tx,
                        DefectReference::ExternalWorkflow,
                        reference_id,
                    )?;
                if !found && !external_found {
                    return Err(forge_work::work_config::rejected_reason(
                        400,
                        "invalid_request",
                        &format!("defect.{field}"),
                    ));
                }
            }
        }
        let task_id = Uuid::new_v4();
        dao.insert_task(
            tx,
            QueuedTask {
                id: task_id,
                title: &title,
                intent: &intent,
                recipe: &recipe_document,
                auto_repair: request.auto_repair || has_workflow,
                review_required: request.mode == "implement",
            },
        )?;
        if request.task_kind == "defect" {
            dao.save_defect(tx, task_id, &defect)?;
        }
        ensure_review_policy(tx, store, &request.project_alias, task_id)?;
        let mut workflow_id: Option<Uuid> = None;
        let mut effective_snapshot: Option<Value> = None;
        if let Some(snapshot) = native_snapshot {
            let snapshot = snapshot.clone();
            let digest = snapshot["policy_digest"].as_str().ok_or_else(|| {
                forge_work::WorkError::store("Workflow snapshot has no policy digest")
            })?;
            effective_snapshot = Some(snapshot.clone());
            workflow_id = Some(dao.insert_workflow(tx, task_id, digest, &snapshot)?);
        }
        if dao.identity_ready(tx)? {
            let subject = format!("{}:{}", request.agent_profile, request.mode);
            let recipe_id = dao.register_identity(
                tx,
                "recipe",
                &subject,
                &recipe_document,
                &request.recipe_digest,
            )?;
            let mut policy_id: Option<Uuid> = None;
            if let Some(snapshot) = &effective_snapshot {
                let digest = snapshot["policy_digest"].as_str().ok_or_else(|| {
                    forge_work::WorkError::store("Workflow snapshot has no policy digest")
                })?;
                let mut document = snapshot.clone();
                if let Some(object) = document.as_object_mut() {
                    object.remove("policy_digest");
                }
                let subject = store
                    .catalog
                    .as_ref()
                    .map(|config| {
                        config.policy_identity_subject(
                            &request.project_alias,
                            "workflow_policy",
                            snapshot,
                        )
                    })
                    .unwrap_or_else(|| "policy".into());
                policy_id = Some(dao.register_identity(
                    tx,
                    "workflow_policy",
                    &subject,
                    &document,
                    digest,
                )?);
            }
            dao.save_identities(tx, task_id, recipe_id, workflow_id, policy_id)?;
        }
        let receipt = serde_json::json!({
            "task_id": task_id.to_string(),
            "project_alias": request.project_alias,
            "revision": 1,
            "status": "queued",
            "recipe_digest": request.recipe_digest,
            "actor": actor_json(&request.actor),
        });
        insert_event(
            tx,
            &store.owner,
            &request.project_alias,
            task_id,
            "queued",
            receipt.clone(),
            crate::work_rows::EventOptions {
                actor: &request.actor,
                cause: None,
                first: true,
            },
        )?;
        if is_external {
            super::external_workflow::enqueue_work_admission(
                tx,
                store,
                &request.project_alias,
                task_id,
                &request.agent_profile,
            )?;
        }
        if let Some(authority) = &request.delivery_admission {
            if !dao.bind_delivery_repair(tx, authority, task_id, &receipt)? {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
        }
        notify(tx)?;
        let outcome = outcome_for(tx, &store.owner, &request.project_alias, task_id, 1, false)?;
        crate::dao::kernel_dual_write::on_submit(
            tx,
            store,
            request,
            task_id,
            &title,
            &defect,
            effective_snapshot.as_ref(),
            is_external,
            outcome.receipt_id,
        )?;
        Ok(outcome.with_recorded_receipt(receipt.clone()))
    })
}
