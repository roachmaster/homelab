//! Stage the workspace proxy with typed store and execution clients.

use crate::worker::workspace_sync::{Assignment, Proxy};
use forge_core::{bootstrap::PreparedGroup, provider::Factory};

pub const WORKSPACE_STORE_BINDING: &str = "forge.workspace.store";

pub struct WorkspaceProxyRecipe<J, R> {
    assignment: Assignment,
    sync: J,
    repair: R,
}

impl<J, R> WorkspaceProxyRecipe<J, R> {
    pub fn bind<S>(self, store: S) -> WorkspaceProxyFactory<S, J, R> {
        WorkspaceProxyFactory {
            assignment: self.assignment,
            sync: self.sync,
            repair: self.repair,
            store,
        }
    }
}

pub struct WorkspaceProxyFactory<S, J, R> {
    assignment: Assignment,
    store: S,
    sync: J,
    repair: R,
}

impl<S: Clone, J: Clone, R: Clone> Factory<Proxy<S, J, R>> for WorkspaceProxyFactory<S, J, R> {
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<Proxy<S, J, R>, Self::Error> {
        Ok(Proxy::new(
            self.assignment.clone(),
            self.store.clone(),
            self.sync.clone(),
            self.repair.clone(),
        ))
    }
}

pub fn register_workspace_proxy<J, R>(
    assignment: Assignment,
    sync: J,
    repair: R,
) -> Result<PreparedGroup<WorkspaceProxyRecipe<J, R>>, String> {
    assignment.validate()?;
    PreparedGroup::new(
        "forge.workspace.proxy",
        &["workspace-proxy"],
        &[WORKSPACE_STORE_BINDING],
        WorkspaceProxyRecipe {
            assignment,
            sync,
            repair,
        },
    )
    .map_err(|error| error.to_string())
}
