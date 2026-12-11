//! Select the workspace ledger's owner-scoped transaction provider.

use crate::dao::workspace_jobs::{PublishOrders, RepairOrders, SyncOrders, WorkspaceOrders};
use crate::dao::workspace_sync::PgWorkspaceStore;
use crate::io_client::TransactionClient;
use crate::PgConfig;
use forge_core::{bootstrap::PreparedGroup, io_client::IoClient, provider::Factory};
use forge_work::worker::workspace_sync::{
    Assignment, BundleVerificationCompletion, DisabledVerificationObserver, VerificationLookup,
    WorkspacePublishHandoffTask,
};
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
    validate_workspace_config(&config, &assignment)?;
    register_workspace_store_with(assignment, holder, super::native_transactions(config))
}

fn validate_workspace_config(config: &PgConfig, assignment: &Assignment) -> Result<(), String> {
    config.validate().map_err(|error| error.to_string())?;
    if config.owner != assignment.scope.owner || config.user != "forge_agent" {
        return Err("workspace store requires its configured owner and trusted ledger role".into());
    }
    Ok(())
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
        &[forge_work::worker::boot::WORKSPACE_STORE_BINDING],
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
        forge_work::worker::workspace_sync::Proxy<PgWorkspaceStore, J, R>,
    ),
    String,
> {
    let proxy =
        forge_work::worker::boot::register_workspace_proxy(assignment.clone(), sync, repair)?;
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

/// Compose the workspace actor with `Sync`, `Repair`, and `Publish` order clients.
pub fn create_workspace_proxy_with_publish<J: Clone, R: Clone, P: Clone>(
    store: PreparedGroup<WorkspaceStoreFactory>,
    assignment: Assignment,
    sync: J,
    repair: R,
    publish: P,
) -> Result<
    (
        PgWorkspaceStore,
        forge_work::worker::workspace_sync::Proxy<PgWorkspaceStore, J, R, P>,
    ),
    String,
> {
    create_workspace_proxy_with_publish_and_verifier(
        store,
        assignment,
        sync,
        repair,
        publish,
        DisabledVerificationObserver,
    )
}

/// Compose the workspace actor with `Sync`, `Repair`, `Publish`, and an injected
/// verifier-receipt observer that automatically triggers `WorkspacePublishHandoffTask`.
pub fn create_workspace_proxy_with_publish_and_verifier<J: Clone, R: Clone, P: Clone, V: Clone>(
    store: PreparedGroup<WorkspaceStoreFactory>,
    assignment: Assignment,
    sync: J,
    repair: R,
    publish: P,
    verifier: V,
) -> Result<
    (
        PgWorkspaceStore,
        forge_work::worker::workspace_sync::Proxy<PgWorkspaceStore, J, R, P, V>,
    ),
    String,
> {
    let proxy = forge_work::worker::boot::register_workspace_proxy_with_publish_and_verifier(
        assignment.clone(),
        sync,
        repair,
        publish,
        verifier,
    )?;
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

/// The installed proxy and restart path use the same registry and Job admission
/// client. Only the trusted Job controller can record stop and publication evidence.
pub fn installed_workspace_proxy(
    config: PgConfig,
    assignment: Assignment,
    holder: Uuid,
) -> Result<
    impl forge_core::task::Task<
        Input = (),
        Output = forge_work::worker::workspace_sync::Turn,
        Error = forge_work::worker::workspace_sync::SyncError,
    >,
    String,
> {
    installed_workspace_proxy_with_verifier(
        config,
        assignment,
        holder,
        DisabledVerificationObserver,
    )
}

/// Compose the installed workspace proxy with an injected verifier-receipt observer
/// so passing bundle verifications automatically drive the M0088 publish handoff.
pub fn installed_workspace_proxy_with_verifier<V>(
    config: PgConfig,
    assignment: Assignment,
    holder: Uuid,
    verifier: V,
) -> Result<
    impl forge_core::task::Task<
        Input = (),
        Output = forge_work::worker::workspace_sync::Turn,
        Error = forge_work::worker::workspace_sync::SyncError,
    >,
    String,
>
where
    V: IoClient<
            Request = VerificationLookup,
            Response = Option<BundleVerificationCompletion>,
            Error = String,
        > + Clone,
{
    validate_workspace_config(&config, &assignment)?;
    installed_workspace_proxy_with_verifier_transactions(
        assignment,
        holder,
        super::native_transactions(config),
        verifier,
    )
}

pub fn installed_workspace_proxy_with(
    assignment: Assignment,
    holder: Uuid,
    transactions: Arc<dyn TransactionClient>,
) -> Result<
    impl forge_core::task::Task<
        Input = (),
        Output = forge_work::worker::workspace_sync::Turn,
        Error = forge_work::worker::workspace_sync::SyncError,
    >,
    String,
> {
    installed_workspace_proxy_with_verifier_transactions(
        assignment,
        holder,
        transactions,
        DisabledVerificationObserver,
    )
}

pub fn installed_workspace_proxy_with_verifier_transactions<V>(
    assignment: Assignment,
    holder: Uuid,
    transactions: Arc<dyn TransactionClient>,
    verifier: V,
) -> Result<
    impl forge_core::task::Task<
        Input = (),
        Output = forge_work::worker::workspace_sync::Turn,
        Error = forge_work::worker::workspace_sync::SyncError,
    >,
    String,
>
where
    V: IoClient<
            Request = VerificationLookup,
            Response = Option<BundleVerificationCompletion>,
            Error = String,
        > + Clone,
{
    let store = register_workspace_store_with(assignment.clone(), holder, transactions.clone())?;
    let orders = WorkspaceOrders::new(transactions, assignment.clone(), holder);
    create_workspace_proxy_with_publish_and_verifier(
        store,
        assignment,
        SyncOrders(orders.clone()),
        RepairOrders(orders.clone()),
        PublishOrders(orders),
        verifier,
    )
    .map(|(_, proxy)| proxy)
}

/// Compose the installed verification-completion -> Publish-order handoff task
/// through the same startup registry. Records authoritative receipts via M0088
/// `forge_agent.record_verified_publish_receipt`, promotes the fenced writer
/// lease to `Publish`, and admits the `Publish` order through `PublishOrders`.
pub fn installed_workspace_publish_handoff(
    config: PgConfig,
    assignment: Assignment,
    holder: Uuid,
) -> Result<WorkspacePublishHandoffTask<PgWorkspaceStore, PublishOrders>, String> {
    validate_workspace_config(&config, &assignment)?;
    installed_workspace_publish_handoff_with(assignment, holder, super::native_transactions(config))
}

pub fn installed_workspace_publish_handoff_with(
    assignment: Assignment,
    holder: Uuid,
    transactions: Arc<dyn TransactionClient>,
) -> Result<WorkspacePublishHandoffTask<PgWorkspaceStore, PublishOrders>, String> {
    let store_group =
        register_workspace_store_with(assignment.clone(), holder, transactions.clone())?;
    let orders = PgWorkspaceStore::new(transactions, assignment.clone(), holder).publish_orders();
    let handoff_group =
        forge_work::worker::boot::register_workspace_publish_handoff(assignment.clone(), orders)?;
    let frozen = forge_core::bootstrap::Registry::new()
        .register(store_group)
        .map_err(|error| error.to_string())?
        .register(handoff_group)
        .map_err(|error| error.to_string())?
        .freeze()
        .map_err(|error| error.to_string())?;
    let (((), store_factory), handoff_recipe) = frozen.into_factories();
    if store_factory.assignment != assignment {
        return Err("workspace publish handoff and database assignment differ".into());
    }
    let store = store_factory.create().unwrap();
    handoff_recipe.bind(store).create()
}
