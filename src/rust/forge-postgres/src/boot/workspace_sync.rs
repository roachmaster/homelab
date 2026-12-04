//! Select the workspace ledger's owner-scoped transaction provider.

use crate::dao::workspace_sync::PgWorkspaceStore;
use crate::io_client::TransactionClient;
use crate::PgConfig;
use forge_core::{bootstrap::PreparedGroup, provider::Factory};
use forge_work_worker::workspace_sync::Assignment;
use std::sync::Arc;
use uuid::Uuid;

pub struct WorkspaceStoreFactory {
    assignment: Assignment,
    holder: Uuid,
    transactions: Arc<dyn TransactionClient>,
}

impl Factory<PgWorkspaceStore> for WorkspaceStoreFactory {
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<PgWorkspaceStore, Self::Error> {
        Ok(PgWorkspaceStore::new(
            self.transactions.clone(),
            self.assignment.clone(),
            self.holder,
        ))
    }
}

pub fn register_workspace_store(
    config: PgConfig,
    assignment: Assignment,
    holder: Uuid,
) -> Result<PreparedGroup<WorkspaceStoreFactory>, String> {
    config.validate().map_err(|error| error.to_string())?;
    if config.owner != assignment.scope.owner || config.user != "forge_agent" {
        return Err("workspace store requires its configured owner and forge_agent role".into());
    }
    register_workspace_store_with(assignment, holder, super::native_transactions(config))
}

pub fn register_workspace_store_with(
    assignment: Assignment,
    holder: Uuid,
    transactions: Arc<dyn TransactionClient>,
) -> Result<PreparedGroup<WorkspaceStoreFactory>, String> {
    assignment.validate()?;
    if holder.is_nil() {
        return Err("workspace store requires a non-nil proxy identity".into());
    }
    PreparedGroup::new(
        "forge.pg.workspace_sync",
        &[forge_work_worker::boot::WORKSPACE_STORE_BINDING],
        &[],
        WorkspaceStoreFactory {
            assignment,
            holder,
            transactions,
        },
    )
    .map_err(|error| error.to_string())
}

/// Compose the workspace actor after both registrations freeze.
/// The host selects the two runtime Job clients before this boundary.
pub fn create_workspace_proxy<J: Clone, R: Clone>(
    store: PreparedGroup<WorkspaceStoreFactory>,
    assignment: Assignment,
    sync: J,
    repair: R,
) -> Result<
    (
        PgWorkspaceStore,
        forge_work_worker::workspace_sync::Proxy<PgWorkspaceStore, J, R>,
    ),
    String,
> {
    let proxy =
        forge_work_worker::boot::register_workspace_proxy(assignment.clone(), sync, repair)?;
    let frozen = forge_core::bootstrap::Registry::new()
        .register(store)
        .map_err(|error| error.to_string())?
        .register(proxy)
        .map_err(|error| error.to_string())?
        .freeze()
        .map_err(|error| error.to_string())?;
    let (((), store), proxy) = frozen.into_factories();
    if store.assignment != assignment {
        return Err("workspace proxy and database assignment differ".into());
    }
    let store = store.create().unwrap();
    let proxy = proxy.bind(store.clone()).create().unwrap();
    Ok((store, proxy))
}
