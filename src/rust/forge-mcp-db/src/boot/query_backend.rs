//! Builds the live query backend after the gateway's selected registry freezes.

use super::{BootError, BACKEND_BINDING};
use crate::backend::{Backend, NativeQueryClient, QueryClient};
use forge_core::{
    bootstrap::{PreparedGroup, Registry},
    provider::Factory,
};
use std::{path::PathBuf, sync::Arc};

/// Factory for a gateway-scoped client that opens one session per query.
#[derive(Clone)]
pub struct BackendFactory {
    recipe: QueryRecipe,
}

#[derive(Clone)]
enum QueryRecipe {
    Native {
        dsn: String,
        timeout: i64,
        password_file: Option<PathBuf>,
    },
    Injected(Arc<QueryClient>),
}

impl std::fmt::Debug for BackendFactory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BackendFactory")
            .finish_non_exhaustive()
    }
}

impl BackendFactory {
    pub(crate) fn native(dsn: String, timeout: i64, password_file: Option<PathBuf>) -> Self {
        Self {
            recipe: QueryRecipe::Native {
                dsn,
                timeout,
                password_file,
            },
        }
    }
}

impl Factory<Arc<Backend>> for BackendFactory {
    type Error = BootError;

    fn create(&self) -> Result<Arc<Backend>, BootError> {
        let client: Arc<QueryClient> = match &self.recipe {
            QueryRecipe::Native {
                dsn,
                timeout,
                password_file,
            } => Arc::new(NativeQueryClient::new(
                dsn.clone(),
                *timeout,
                password_file.clone(),
            )),
            QueryRecipe::Injected(client) => client.clone(),
        };
        Ok(Arc::new(Backend::with_client(client)))
    }
}

/// Selects and constructs the gateway's production read-only client.
pub fn assemble_backend(
    dsn: String,
    timeout: i64,
    password_file: Option<PathBuf>,
) -> Result<Backend, BootError> {
    assemble(BackendFactory::native(dsn, timeout, password_file))
}

/// Assembles the same backend with a host-supplied query client.
pub fn assemble_backend_with(client: Arc<QueryClient>) -> Result<Backend, BootError> {
    assemble(BackendFactory {
        recipe: QueryRecipe::Injected(client),
    })
}

fn assemble(factory: BackendFactory) -> Result<Backend, BootError> {
    let group = PreparedGroup::new(BACKEND_BINDING, &[BACKEND_BINDING], &[], factory)
        .map_err(BootError::Registration)?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|rejected| BootError::Registration(rejected.reason().clone()))?
        .freeze()
        .map_err(|rejected| BootError::Construction(rejected.reason().to_string()))?;
    let ((), factory) = frozen.into_factories();
    Ok(Arc::unwrap_or_clone(factory.create()?))
}

#[cfg(test)]
#[path = "tests/query_backend.rs"]
mod tests;
