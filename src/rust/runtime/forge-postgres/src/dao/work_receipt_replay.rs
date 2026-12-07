//! Receipt-only exact control lookup. No lifecycle write or catalog resolution.
use crate::{
    work_common::{advisory_lock, col, run_tx, work_err, MAX_REVISION},
    work_store::PgWorkStore,
};
use forge_work::{control_replay::ControlReplayRequest, ControlOutcome, WorkError};
use serde_json::Value;
pub(crate) fn lookup(
    store: &PgWorkStore,
    request: &ControlReplayRequest,
) -> Result<Option<ControlOutcome>, WorkError> {
    if !(1..=MAX_REVISION).contains(&request.expected_revision)
        || request.intent_digest.len() != 64
        || !request
            .intent_digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(WorkError::rejected(400, "invalid_request"));
    }
    run_tx(store, |tx| {
        // Match each writer's existing lock order: Resume/Plan take the
        // project lock before the task; Review/Repair lock only the task.
        if matches!(
            request.action,
            forge_work::control_replay::ControlReplayAction::Resume
                | forge_work::control_replay::ControlReplayAction::PlanDecide
        ) {
            advisory_lock(tx, &store.owner, &request.project_alias)?;
        }
        let Some(mode)=tx.call_scalar::<String>("SELECT mode FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",&[&store.owner,&request.project_alias,&request.task_id]).map_err(work_err)? else{return Err(WorkError::not_found("task"));};
        if request
            .allowed_modes
            .as_ref()
            .is_some_and(|modes| !modes.contains(&mode))
        {
            return Err(WorkError::rejected(403, "denied"));
        }
        let rows=tx.query_rows("SELECT action,intent_digest,receipt_json FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4",&[&store.owner,&request.project_alias,&request.task_id,&request.idempotency_key]).map_err(work_err)?;
        if rows.len() > 1 {
            return Err(WorkError::store("Ambiguous recorded receipt"));
        }
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        if col::<String>(row, "action")? != request.action.as_str()
            || col::<String>(row, "intent_digest")? != request.intent_digest
        {
            return Err(WorkError::rejected(409, "idempotency_conflict"));
        }
        let receipt: Value = col(row, "receipt_json")?;
        let revision = receipt["revision"]
            .as_i64()
            .filter(|n| (1..=MAX_REVISION).contains(n))
            .ok_or_else(|| WorkError::store("Invalid recorded receipt revision"))?;
        crate::work_rows::outcome_for(
            tx,
            &store.owner,
            &request.project_alias,
            request.task_id,
            revision,
            true,
        )
        .map(|outcome| Some(outcome.with_recorded_receipt(receipt)))
    })
}
