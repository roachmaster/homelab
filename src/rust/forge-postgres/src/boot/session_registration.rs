//! Registers worker and reconciler session factories.

use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::error::AdapterError;
use forge_core::bootstrap::PreparedGroup;

pub fn register_worker(
    config: PgConfig,
) -> Result<PreparedGroup<DatabaseSessionFactory>, AdapterError> {
    config.validate()?;
    Ok(PreparedGroup::new(
        "forge.postgres.worker",
        &["pg-worker-session"],
        &[],
        DatabaseSessionFactory::new(config),
    )
    .expect("fixed postgres worker group"))
}

pub fn register_reconciler(
    config: PgConfig,
) -> Result<PreparedGroup<DatabaseSessionFactory>, AdapterError> {
    config.validate()?;
    Ok(PreparedGroup::new(
        "forge.postgres.reconciler",
        &["pg-reconciler-session"],
        &[],
        DatabaseSessionFactory::new(config),
    )
    .expect("fixed postgres reconciler group"))
}
