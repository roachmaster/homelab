//! Closed workflow writes on the current SQL handle. Domain proofs are checked
//! under the existing locks before a transaction-bound internal permit is minted.
use super::handle::WorkflowTxImpl;
use crate::{
    work_common::{col, require_project, work_err},
    work_store::PgWorkStore,
    work_transition::{Operation, Target, ValidatedTransition},
};
use forge_work::{
    workflow_transition::WorkflowTransition, workflow_tx::WorkflowTx, ControlOutcome, WorkError,
};
use serde_json::Value;
use uuid::Uuid;
fn denied() -> WorkError {
    WorkError::rejected(403, "denied")
}
fn missing() -> WorkError {
    WorkError::rejected(503, "unavailable")
}
fn task(
    handle: &mut WorkflowTxImpl<'_, '_, '_, '_>,
    store: &PgWorkStore,
    project: &str,
    id: Uuid,
) -> Result<Value, WorkError> {
    require_project(store, project)?;
    let task = handle
        .task_in_project(project, id, true)?
        .ok_or_else(|| WorkError::not_found("task"))?;
    if task["owner_id"].as_str() != Some(store.owner.as_str())
        || task["project_alias"].as_str() != Some(project)
        || task["id"].as_str() != Some(id.to_string().as_str())
    {
        return Err(denied());
    }
    Ok(task)
}
fn target<'a>(task: &Value, project: &'a str) -> Result<Target<'a>, WorkError> {
    Ok(Target {
        project,
        task: task["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(missing)?,
        revision: task["revision"].as_i64().ok_or_else(missing)?,
        workflow_required: task["workflow_required"].as_bool().ok_or_else(missing)?,
    })
}
fn receipt(outcome: ControlOutcome) -> Result<Value, WorkError> {
    outcome.recorded_receipt.ok_or_else(missing)
}
fn resume(
    handle: &mut WorkflowTxImpl<'_, '_, '_, '_>,
    store: &PgWorkStore,
    request: &forge_work::work_requests::ResumeRequest,
    task: &Value,
    recipe: &forge_work::pinned_recipe::PinnedRecipe,
    review_exception: Option<(Option<Uuid>, Uuid)>,
) -> Result<Value, WorkError> {
    let mut permit = ValidatedTransition::bind(
        handle.tx,
        store,
        &target(task, &request.project_alias)?,
        Operation::Resume,
    )
    .with_recipe(recipe);
    if let Some((review, attempt)) = review_exception {
        permit = permit.with_plan_direction(review, attempt);
    }
    receipt(crate::work_admission_resume::resume_in_tx(
        handle.tx, store, request, &permit,
    )?)
}
pub(super) fn execute(
    handle: &mut WorkflowTxImpl<'_, '_, '_, '_>,
    operation: WorkflowTransition<'_>,
) -> Result<Value, WorkError> {
    let store = handle.transition_store.ok_or_else(missing)?;
    let project = match &operation {
        WorkflowTransition::Plan { request, .. } => request.project_alias.as_str(),
        WorkflowTransition::Review { request, .. }
        | WorkflowTransition::ReviewPreparation { request, .. }
        | WorkflowTransition::ReviewOwner { request, .. }
        | WorkflowTransition::ReviewPostfix { request, .. } => request.project_alias.as_str(),
        WorkflowTransition::ResumeCorrected { request, .. }
        | WorkflowTransition::ResumeNativeRetry { request, .. }
        | WorkflowTransition::ResumePlanLineage { request, .. }
        | WorkflowTransition::ResumeUnstarted { request, .. }
        | WorkflowTransition::ResumePlanDirection { request, .. }
        | WorkflowTransition::ResumeProviderModel { request, .. }
        | WorkflowTransition::ResumeBinaryPin { request, .. } => request.project_alias.as_str(),
        WorkflowTransition::Handoff { command, .. } => command.project_alias.as_str(),
    };
    require_project(store, project)?;
    handle.project_lock(project)?;

    match operation {
        WorkflowTransition::Plan {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(handle, &task, "plan")?;
            let permit = ValidatedTransition::bind(
                handle.tx,
                store,
                &target(&task, &request.project_alias)?,
                Operation::Plan,
            )
            .with_recipe(recipe);
            receipt(crate::work_decision_plan::plan_decide_in_tx(
                handle.tx, store, request, &permit,
            )?)
        }
        WorkflowTransition::Review {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(handle, &task, "code")?;
            let permit = ValidatedTransition::bind(
                handle.tx,
                store,
                &target(&task, &request.project_alias)?,
                Operation::Review,
            )
            .with_recipe(recipe)
            .with_attestation(authority.attestation());
            receipt(crate::work_decision_review::review_decide_in_tx(
                handle.tx, store, request, &permit,
            )?)
        }
        WorkflowTransition::ResumeCorrected {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "reviewer_correction")?;
            let workflow=handle.tx.query_rows("SELECT enabled,phase FROM forge_agent.coding_workflows WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 FOR UPDATE",&[&store.owner,&request.project_alias,&authority.workflow_id]).map_err(work_err)?;
            let workflow = workflow.first().ok_or_else(denied)?;
            if !col::<bool>(workflow, "enabled")?
                || col::<String>(workflow, "phase")? != "code_review"
            {
                return Err(denied());
            }
            let peers=handle.tx.query_rows("SELECT status,target_sha256,reviewer_task_id FROM forge_agent.coding_workflow_reviews WHERE owner_id=$1 AND project_alias=$2 AND workflow_review_id=$3 FOR UPDATE",&[&store.owner,&request.project_alias,&authority.peer_id]).map_err(work_err)?;
            let peer = peers.first().ok_or_else(denied)?;
            if col::<String>(peer, "status")? != "reviewing"
                || col::<Option<String>>(peer, "target_sha256")?.as_deref()
                    != Some(authority.target_sha256.as_str())
                || col::<Option<Uuid>>(peer, "reviewer_task_id")? != Some(request.task_id)
            {
                return Err(denied());
            }
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ResumeNativeRetry {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "native_timeout")?;
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ResumePlanLineage {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "plan_lineage_fix")?;
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ResumeUnstarted {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "native_startup")?;
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ResumePlanDirection {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "plan_direction")?;
            resume(
                handle,
                store,
                request,
                &task,
                recipe,
                Some((authority.review_id, authority.attempt_id)),
            )
        }
        WorkflowTransition::ResumeProviderModel {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "provider_model_route")?;
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ResumeBinaryPin {
            request,
            authority,
            recipe,
        } => {
            let task = task(handle, store, &request.project_alias, request.task_id)?;
            authority.validate(&task, "stopped_binary_pin")?;
            resume(handle, store, request, &task, recipe, None)
        }
        WorkflowTransition::ReviewPreparation { request, authority } => {
            crate::work_decision_more::review_decide_bound_in_tx(
                handle.tx,
                store,
                request,
                crate::work_decision_more::BoundAuthority::Preparation(authority),
            )
        }
        WorkflowTransition::ReviewOwner { request, authority } => {
            crate::work_decision_more::review_decide_bound_in_tx(
                handle.tx,
                store,
                request,
                crate::work_decision_more::BoundAuthority::Owner(authority),
            )
        }
        WorkflowTransition::ReviewPostfix { request, authority } => {
            crate::work_decision_more::review_decide_bound_in_tx(
                handle.tx,
                store,
                request,
                crate::work_decision_more::BoundAuthority::Postfix(authority),
            )
        }
        WorkflowTransition::Handoff {
            command,
            target_profile,
            recipe,
            workspace_digest,
            authority,
        } => crate::work_decision_more::handoff_author_full_in_tx(
            handle.tx,
            store,
            command,
            target_profile,
            recipe,
            workspace_digest,
            authority,
        ),
    }
}
