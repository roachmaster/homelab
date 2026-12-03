//! Admits submissions and protects exact replay identity.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::work_common::{
    actor_json, advisory_lock, col, intent_digest, notify, prepare_title, run_tx, work_err,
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

/// Registers one identity in the catalog and returns its id
/// (WorkStore._register_identity).
fn register_identity(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    project_alias: &str,
    kind: &str,
    subject: &str,
    document: &Value,
    legacy_digest: &str,
) -> Result<Uuid, forge_work::WorkError> {
    let params: &[&(dyn ToSql + Sync)] = &[
        &store.owner,
        &project_alias,
        &kind,
        &subject,
        document,
        &legacy_digest,
    ];
    let rows = tx
        .query_rows(
            "SELECT identity_id, generation FROM forge_agent.coding_identity_register($1,$2,$3,$4,$5,$6)",
            params,
        )
        .map_err(work_err)?;
    rows.first()
        .ok_or_else(|| forge_work::WorkError::store("identity register returned no row"))?
        .try_get("identity_id")
        .map_err(|e| forge_work::WorkError::store(e.to_string()))
}

/// Whether the identity catalog (M44) exists yet.
fn identity_ready(tx: &mut crate::tx::Tx<'_, '_>) -> Result<bool, forge_work::WorkError> {
    let rows = tx
        .query_rows(
            "SELECT to_regprocedure('forge_agent.coding_identity_register(text,text,text,text,jsonb,text)') IS NOT NULL AS ready",
            &[],
        )
        .map_err(work_err)?;
    Ok(rows
        .first()
        .and_then(|row| row.try_get("ready").ok())
        .unwrap_or(false))
}

fn recorded_submit(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    request: &forge_work::work_requests::SubmitRequest,
    defect: &Option<Value>,
    intent: &str,
) -> Result<Option<forge_work::ControlOutcome>, forge_work::WorkError> {
    let receipt_params: &[&(dyn ToSql + Sync)] = &[
        &store.owner,
        &request.project_alias,
        &request.idempotency_key,
    ];
    let receipts = tx
            .query_rows(
                "SELECT t.intent_digest, e.payload AS receipt_json FROM forge_agent.coding_tasks t JOIN forge_agent.coding_events e ON (e.owner_id, e.project_alias, e.task_id) = (t.owner_id, t.project_alias, t.id) AND e.sequence = 1 WHERE t.owner_id = $1 AND t.project_alias = $2 AND t.idempotency_key = $3",
                receipt_params,
            )
            .map_err(work_err)?;
    if let Some(receipt) = receipts.first() {
        let stored_intent: String = col(receipt, "intent_digest")?;
        if stored_intent != intent {
            // Fences are submission preconditions, not a different task.
            // Tolerate only the presented/absent/frozen native policy forms.
            let frozen = tx.query_rows("SELECT w.policy_digest,i.workflow_policy_id FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w ON w.workflow_id=t.workflow_id LEFT JOIN forge_agent.coding_task_identities i ON (i.owner_id,i.project_alias,i.task_id)=(t.owner_id,t.project_alias,t.id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.idempotency_key=$3",receipt_params).map_err(work_err)?;
            let mut digests = vec![None, request.workflow_policy_digest.clone()];
            let mut ids = vec![None, request.workflow_policy_id];
            if let Some(frozen) = frozen.first() {
                digests.push(Some(col::<String>(frozen, "policy_digest")?));
                ids.push(col::<Option<Uuid>>(frozen, "workflow_policy_id")?);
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
        let receipt_json: Value = col(receipt, "receipt_json")?;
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
        let count_params: &[&(dyn ToSql + Sync)] = &[&store.owner, &request.project_alias];
        let counts = tx
            .query_rows(
                "SELECT count(*) AS pending FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN ('queued','running','cancel_requested')",
                count_params,
            )
            .map_err(work_err)?;
        let pending: i64 = counts
            .first()
            .ok_or_else(|| forge_work::WorkError::store("pending count missing"))?
            .try_get("pending")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        if pending >= store.max_pending {
            return Err(forge_work::WorkError::rejected(503, "queue_full"));
        }
        if let Some(authority) = &request.delivery_admission {
            if !store.delivery_enabled {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
            let rows = tx
                .query_rows(
                    "SELECT forge_agent.delivery_repair_admit($1,$2,$3,$4)",
                    &[
                        &authority.operation_id,
                        &authority.generation,
                        &authority.lease_token,
                        &intent,
                    ],
                )
                .map_err(work_err)?;
            if !rows
                .first()
                .and_then(|row| row.try_get::<_, bool>(0).ok())
                .unwrap_or(false)
            {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
        }
        let trusted_main = if store.delivery_enabled {
            tx.call_json(
                "SELECT forge_agent.delivery_project_head($1)",
                &[&request.project_alias],
            )
            .map_err(work_err)?
            .and_then(|value| value["commit_sha"].as_str().map(str::to_string))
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
            let heads = tx
                .query_rows(
                    "SELECT a.finish_receipt->'receipt'->>'merge_commit' AS head FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w USING (workflow_id) WHERE a.owner_id = $1 AND a.project_alias = $2 AND a.kind = 'merge' AND a.status = 'completed' AND a.finish_receipt->>'status' = 'merged' AND a.finish_receipt->'receipt'->>'merge_commit' = a.intent->>'merge_commit' AND w.phase = 'completed' ORDER BY a.updated_at DESC, a.action_id DESC LIMIT 1",
                    count_params,
                )
                .map_err(work_err)?;
            if let Some(head_row) = heads.first() {
                let head: Option<String> = head_row
                    .try_get("head")
                    .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
                if let Some(head) = head {
                    if head != request.base_revision {
                        return Err(forge_work::WorkError::rejected(409, "result_mismatch"));
                    }
                }
            }
        }
        let recipe_document =
            pinned_recipe_for(tx, store, &request.project_alias, &request.recipe_digest)?
                .ok_or_else(|| forge_work::WorkError::rejected(503, "unavailable"))?;
        // Discovering references resolve within the exact owner/project.
        // Managed external workflows have their own durable workflow table.
        if let Some(defect) = &defect {
            for (field, table, column) in [
                ("discovering_task_id", "coding_tasks", "id"),
                ("discovering_workflow_id", "coding_workflows", "workflow_id"),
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
                let check_params: &[&(dyn ToSql + Sync)] =
                    &[&store.owner, &request.project_alias, &reference_id];
                let found = tx
                    .query_rows(
                        &format!(
                            "SELECT 1 AS found FROM forge_agent.{table} WHERE owner_id=$1 AND project_alias=$2 AND {column}=$3 FOR SHARE"
                        ),
                        check_params,
                    )
                    .map_err(work_err)?;
                let external_found = found.is_empty()
                    && field == "discovering_workflow_id"
                    && store.catalog.as_ref().is_some_and(|config| config.external_workflow(&request.project_alias).is_some())
                    && !tx.query_rows("SELECT 1 FROM forge_external_workflow.workflows WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 FOR SHARE",check_params).map_err(work_err)?.is_empty();
                if found.is_empty() && !external_found {
                    return Err(forge_work::work_config::rejected_reason(
                        400,
                        "invalid_request",
                        &format!("defect.{field}"),
                    ));
                }
            }
        }
        let task_id = Uuid::new_v4();
        let effective_auto_repair = request.auto_repair || has_workflow;
        let review_required = request.mode == "implement";
        let insert_params: &[&(dyn ToSql + Sync)] = &[
            &store.owner,
            &request.project_alias,
            &task_id,
            &request.idempotency_key,
            &intent,
            &request.base_revision,
            &request.mode,
            &request.agent_profile,
            &title,
            &request.prompt,
            &request.acceptance_criteria,
            &recipe_document,
            &request.recipe_digest,
            &effective_auto_repair,
            &review_required,
        ];
        tx.execute_count(
            "INSERT INTO forge_agent.coding_tasks (owner_id, project_alias, id, idempotency_key, intent_digest, base_revision, mode, agent_profile, title, prompt, acceptance_criteria, pinned_recipe, recipe_digest, status, revision, auto_repair, review_required) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'queued',1,$14,$15)",
            insert_params,
        )
        .map_err(work_err)?;
        if request.task_kind == "defect" {
            let defect_params: &[&(dyn ToSql + Sync)] = &[
                &request.task_kind,
                &defect,
                &store.owner,
                &request.project_alias,
                &task_id,
            ];
            tx.execute_count(
                "UPDATE forge_agent.coding_tasks SET task_kind=$1, defect=$2 WHERE owner_id=$3 AND project_alias=$4 AND id=$5",
                defect_params,
            )
            .map_err(work_err)?;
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
            let workflow_params: &[&(dyn ToSql + Sync)] = &[
                &store.owner,
                &request.project_alias,
                &task_id,
                &digest,
                &snapshot,
            ];
            let rows = tx
                .query_rows(
                    "INSERT INTO forge_agent.coding_workflows(owner_id,project_alias,root_task_id,policy_digest,snapshot) VALUES($1,$2,$3,$4,$5) RETURNING workflow_id",
                    workflow_params,
                )
                .map_err(work_err)?;
            let id: Uuid = rows
                .first()
                .ok_or_else(|| forge_work::WorkError::store("workflow insert returned no row"))?
                .try_get("workflow_id")
                .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
            workflow_id = Some(id);
            let link_params: &[&(dyn ToSql + Sync)] =
                &[&id, &store.owner, &request.project_alias, &task_id];
            tx.execute_count(
                "UPDATE forge_agent.coding_tasks SET workflow_required=true, workflow_id=$1 WHERE owner_id=$2 AND project_alias=$3 AND id=$4",
                link_params,
            )
            .map_err(work_err)?;
        }
        if identity_ready(tx)? {
            let subject = format!("{}:{}", request.agent_profile, request.mode);
            let recipe_id = register_identity(
                tx,
                store,
                &request.project_alias,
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
                policy_id = Some(register_identity(
                    tx,
                    store,
                    &request.project_alias,
                    "workflow_policy",
                    &subject,
                    &document,
                    digest,
                )?);
            }
            let identity_params: &[&(dyn ToSql + Sync)] = &[
                &store.owner,
                &request.project_alias,
                &task_id,
                &recipe_id,
                &workflow_id,
                &policy_id,
            ];
            tx.execute_count(
                "INSERT INTO forge_agent.coding_task_identities(owner_id,project_alias,task_id,recipe_id,workflow_id,workflow_policy_id) VALUES($1,$2,$3,$4,$5,$6)",
                identity_params,
            )
            .map_err(work_err)?;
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
            let rows = tx
                .query_rows(
                    "SELECT forge_agent.delivery_repair_bind($1,$2,$3,$4,$5)",
                    &[
                        &authority.operation_id,
                        &authority.generation,
                        &authority.lease_token,
                        &task_id,
                        &receipt,
                    ],
                )
                .map_err(work_err)?;
            if !rows
                .first()
                .and_then(|row| row.try_get::<_, bool>(0).ok())
                .unwrap_or(false)
            {
                return Err(forge_work::WorkError::rejected(403, "denied"));
            }
        }
        notify(tx)?;
        outcome_for(tx, &store.owner, &request.project_alias, task_id, 1, false)
            .map(|outcome| outcome.with_recorded_receipt(receipt.clone()))
    })
}
