//! Selects the configured external workflow and projects it in the caller's transaction.

use forge_work::external_dto::validate_external_artifact;
use forge_work::external_tx::ExternalTx;
use forge_work::WorkError;
use serde_json::Value;
use uuid::Uuid;

use crate::dao::external_adapter::scoped_external;
use crate::tx::Tx;

/// Enqueue through the existing external port in the caller's admission
/// transaction. The selected workflow object is private to this operation;
/// no coordinator, dispatcher or provider loop is started here.
pub(crate) fn enqueue_work_admission(
    tx: &mut Tx<'_, '_>,
    store: &crate::work_store::PgWorkStore,
    project: &str,
    task: Uuid,
    profile: &str,
) -> Result<Uuid, WorkError> {
    let config = store
        .catalog
        .as_ref()
        .ok_or_else(|| WorkError::rejected(503, "unavailable"))?;
    if !config
        .profile(profile)
        .is_some_and(|profile| profile.is_external() && profile.execution_enabled)
    {
        return Err(WorkError::rejected(503, "unavailable"));
    }
    let mut handle = scoped_external(tx, &store.owner);
    if let Some(workflow) =
        crate::runner_composition::build_external_store(config, store.transactions.client())?
    {
        if workflow.manages(project) {
            return workflow.admit(&mut handle, project, task);
        }
    }
    handle.enqueue(project, task)
}

/// Existing scoped external history reads in the caller's coherent snapshot.
pub(crate) fn project_workflow(
    tx: &mut Tx<'_, '_>,
    store: &crate::work_store::PgWorkStore,
    project: &str,
    task: Uuid,
) -> Result<Option<Value>, WorkError> {
    let Some(config) = store.catalog.as_ref() else {
        return Ok(None);
    };
    let Some(workflow) =
        crate::runner_composition::build_external_store(config, store.transactions.client())?
    else {
        return Ok(None);
    };
    workflow.project(&mut scoped_external(tx, &store.owner), project, task)
}

pub(crate) fn project_work_task(
    tx: &mut Tx<'_, '_>,
    store: &crate::work_store::PgWorkStore,
    project: &str,
    task: Uuid,
    profile: &str,
) -> Result<(Option<Value>, Option<Value>), WorkError> {
    let Some(config) = store.catalog.as_ref() else {
        return Ok((None, None));
    };
    let workflow = project_workflow(tx, store, project, task)?;
    let artifact = if config
        .profile(profile)
        .is_some_and(|profile| profile.is_external())
    {
        scoped_external(tx, &store.owner)
            .artifact_by_task(project, task)?
            .map(|artifact| validate_external_artifact(&artifact).map_err(WorkError::store))
            .transpose()?
    } else {
        None
    };
    Ok((workflow, artifact))
}
