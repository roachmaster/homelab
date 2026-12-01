//! The ExternalTx port over PgSession/Tx (F6): the
//! forge_external_workflow.* tables plus the coding_* reads
//! the external process manager interleaves, rows rendered
//! through to_jsonb in the Python dict shape. Also the
//! ExternalWorkDAO (work_external.py) over the same port and
//! the PgExternalWorkflow composition the host binds.

use serde_json::Value;
use uuid::Uuid;

use forge_core::provider::Factory;

use forge_work::external_dto::validate_external_artifact;
use forge_work::external_tx::{ExternalTx, ExternalTxFactory};
use forge_work::work_error::WorkError;

use crate::error::AdapterError;
use crate::factory::PgSessionFactory;
use crate::tx::Tx;
use crate::work_common::work_err;

const MARKER: &str = "forge-work: parked WorkError";

pub struct PgExternalTxFactory {
    factory: PgSessionFactory,
    owner: String,
}

impl PgExternalTxFactory {
    pub fn new(factory: PgSessionFactory, owner: String) -> Self {
        Self { factory, owner }
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }
}

impl ExternalTxFactory for PgExternalTxFactory {
    fn run(
        &self,
        read_only: bool,
        body: &mut dyn FnMut(&mut dyn ExternalTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut session = self.factory.create().map_err(work_err)?;
        let slot: std::cell::RefCell<Option<WorkError>> = std::cell::RefCell::new(None);
        let owner = self.owner.clone();
        let out = session.in_tx(|tx| {
            if read_only {
                tx.call_void("SET TRANSACTION READ ONLY", &[])?;
            }
            // work_external_workflow._transaction's local
            // timeouts (the WorkStore's are 5s; the external
            // store sets 4s).
            tx.call_void("SET LOCAL lock_timeout='4s'", &[])?;
            tx.call_void("SET LOCAL statement_timeout='10s'", &[])?;
            let mut handle = ExternalTxImpl { tx, owner: &owner };
            match body(&mut handle) {
                Ok(value) => Ok(value),
                Err(error) => {
                    *slot.borrow_mut() = Some(error);
                    Err(AdapterError::Protocol(MARKER.to_string()))
                }
            }
        });
        match out {
            Ok(value) => Ok(value),
            Err(adapter) => match slot.into_inner() {
                Some(error) => Err(error),
                None => Err(work_err(adapter)),
            },
        }
    }
}

pub(super) struct ExternalTxImpl<'x, 't, 'c, 'o> {
    pub(super) tx: &'x mut Tx<'t, 'c>,
    pub(super) owner: &'o str,
}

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
    let mut handle = ExternalTxImpl {
        tx,
        owner: &store.owner,
    };
    if let Some(workflow) =
        crate::runner_composition::build_external_store(config, store.factory.config())?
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
        crate::runner_composition::build_external_store(config, store.factory.config())?
    else {
        return Ok(None);
    };
    workflow.project(
        &mut ExternalTxImpl {
            tx,
            owner: &store.owner,
        },
        project,
        task,
    )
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
    let mut handle = ExternalTxImpl {
        tx,
        owner: &store.owner,
    };
    let workflow = project_workflow(handle.tx, store, project, task)?;
    let artifact = if config
        .profile(profile)
        .is_some_and(|profile| profile.is_external())
    {
        handle
            .artifact_by_task(project, task)?
            .map(|artifact| validate_external_artifact(&artifact).map_err(WorkError::store))
            .transpose()?
    } else {
        None
    };
    Ok((workflow, artifact))
}

mod dao;
mod retry_events;
mod sql;

#[cfg(test)]
#[allow(unused_imports)]
use sql::{bind, col_type, is_int4_column, placeholder, Params, Ty};

mod tx;

pub use dao::{ExternalWorkDAO, PgExternalWorkflow};

#[cfg(test)]
#[path = "../external_adapter_test.rs"]
mod tests;
