//! Stage the workspace proxy and publish-handoff tasks with typed store and execution clients.

use crate::worker::workspace_sync::{
    Assignment, DisabledPublishOrders, DisabledVerificationObserver, Proxy,
    WorkspacePublishHandoffTask,
};
use forge_core::{bootstrap::PreparedGroup, provider::Factory};

pub const WORKSPACE_STORE_BINDING: &str = "forge.workspace.store";

pub struct WorkspaceProxyRecipe<J, R, P = DisabledPublishOrders, V = DisabledVerificationObserver> {
    assignment: Assignment,
    sync: J,
    repair: R,
    publish: P,
    verifier: V,
}

impl<J, R, P, V> WorkspaceProxyRecipe<J, R, P, V> {
    pub fn bind<S>(self, store: S) -> WorkspaceProxyFactory<S, J, R, P, V> {
        WorkspaceProxyFactory {
            assignment: self.assignment,
            sync: self.sync,
            repair: self.repair,
            publish: self.publish,
            verifier: self.verifier,
            store,
        }
    }
}

pub struct WorkspaceProxyFactory<
    S,
    J,
    R,
    P = DisabledPublishOrders,
    V = DisabledVerificationObserver,
> {
    assignment: Assignment,
    store: S,
    sync: J,
    repair: R,
    publish: P,
    verifier: V,
}

impl<S: Clone, J: Clone, R: Clone, P: Clone, V: Clone> Factory<Proxy<S, J, R, P, V>>
    for WorkspaceProxyFactory<S, J, R, P, V>
{
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<Proxy<S, J, R, P, V>, Self::Error> {
        Ok(Proxy::with_publish_and_verifier(
            self.assignment.clone(),
            self.store.clone(),
            self.sync.clone(),
            self.repair.clone(),
            self.publish.clone(),
            self.verifier.clone(),
        ))
    }
}

pub fn register_workspace_proxy<J, R>(
    assignment: Assignment,
    sync: J,
    repair: R,
) -> Result<
    PreparedGroup<WorkspaceProxyRecipe<J, R, DisabledPublishOrders, DisabledVerificationObserver>>,
    String,
> {
    register_workspace_proxy_with_publish_and_verifier(
        assignment,
        sync,
        repair,
        DisabledPublishOrders,
        DisabledVerificationObserver,
    )
}

pub fn register_workspace_proxy_with_publish<J, R, P>(
    assignment: Assignment,
    sync: J,
    repair: R,
    publish: P,
) -> Result<PreparedGroup<WorkspaceProxyRecipe<J, R, P, DisabledVerificationObserver>>, String> {
    register_workspace_proxy_with_publish_and_verifier(
        assignment,
        sync,
        repair,
        publish,
        DisabledVerificationObserver,
    )
}

pub fn register_workspace_proxy_with_publish_and_verifier<J, R, P, V>(
    assignment: Assignment,
    sync: J,
    repair: R,
    publish: P,
    verifier: V,
) -> Result<PreparedGroup<WorkspaceProxyRecipe<J, R, P, V>>, String> {
    assignment.validate()?;
    PreparedGroup::new(
        "forge.workspace.proxy",
        &["workspace-proxy"],
        &[WORKSPACE_STORE_BINDING],
        WorkspaceProxyRecipe {
            assignment,
            sync,
            repair,
            publish,
            verifier,
        },
    )
    .map_err(|error| error.to_string())
}

pub struct WorkspacePublishHandoffRecipe<P> {
    assignment: Assignment,
    orders: P,
}

impl<P> WorkspacePublishHandoffRecipe<P> {
    pub fn bind<S>(self, store: S) -> WorkspacePublishHandoffFactory<S, P> {
        WorkspacePublishHandoffFactory {
            assignment: self.assignment,
            store,
            orders: self.orders,
        }
    }
}

pub struct WorkspacePublishHandoffFactory<S, P> {
    assignment: Assignment,
    store: S,
    orders: P,
}

impl<S: Clone, P: Clone> Factory<WorkspacePublishHandoffTask<S, P>>
    for WorkspacePublishHandoffFactory<S, P>
{
    type Error = String;

    fn create(&self) -> Result<WorkspacePublishHandoffTask<S, P>, Self::Error> {
        WorkspacePublishHandoffTask::new(
            self.assignment.clone(),
            self.store.clone(),
            self.orders.clone(),
        )
    }
}

pub fn register_workspace_publish_handoff<P>(
    assignment: Assignment,
    orders: P,
) -> Result<PreparedGroup<WorkspacePublishHandoffRecipe<P>>, String> {
    assignment.validate()?;
    PreparedGroup::new(
        "forge.workspace.publish_handoff",
        &["workspace-publish-handoff"],
        &[WORKSPACE_STORE_BINDING],
        WorkspacePublishHandoffRecipe { assignment, orders },
    )
    .map_err(|error| error.to_string())
}
