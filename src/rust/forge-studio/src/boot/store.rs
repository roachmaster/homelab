//! Composes the native store for the Studio API and worker roles.

use super::{BootError, StoreFactory, STORE_BINDING};
use crate::store::Store;
use forge_core::{
    bootstrap::{PreparedGroup, Registry},
    provider::Factory,
};

/// Validates and freezes the selected role's database recipe before creating its store.
pub fn assemble_store(dsn: String) -> Result<Store, BootError> {
    if dsn.trim().is_empty() {
        return Err(BootError::Configuration("dsn must not be empty".into()));
    }
    let group = PreparedGroup::new(STORE_BINDING, &[STORE_BINDING], &[], StoreFactory { dsn })
        .map_err(BootError::Registration)?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|rejected| BootError::Registration(rejected.reason().clone()))?
        .freeze()
        .map_err(|rejected| BootError::Construction(rejected.reason().to_string()))?;
    let ((), factory) = frozen.into_factories();
    Ok(factory.create()?.into_store())
}

#[cfg(test)]
#[path = "tests/store.rs"]
mod tests;
