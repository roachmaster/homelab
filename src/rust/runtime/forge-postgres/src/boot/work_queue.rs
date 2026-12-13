//! Effect-free `PreparedGroup` registrar for `PgWorkQueueStore`.

use crate::config::PgConfig;
use crate::dao::work_queue::PgWorkQueueStore;
use crate::error::AdapterError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::WORK_QUEUE_STORE_BINDING;

pub const WORK_QUEUE_STORE_GROUP_ID: &str = "forge.pg.work_queue_store";

/// Factory producing `PgWorkQueueStore` instances after `Registry::freeze()`.
#[derive(Clone, Debug)]
pub struct WorkQueueStoreFactory {
    config: PgConfig,
    visibility_boundary: VisibilityBoundary,
}

impl WorkQueueStoreFactory {
    pub fn config(&self) -> &PgConfig {
        &self.config
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }
}

impl Factory<PgWorkQueueStore> for WorkQueueStoreFactory {
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<PgWorkQueueStore, Self::Error> {
        Ok(PgWorkQueueStore::new(
            self.config.clone(),
            self.visibility_boundary,
        ))
    }
}

/// Stage `WorkQueueStoreFactory` in a `PreparedGroup` after validating `PgConfig` (zero I/O).
pub fn register_work_queue_store(
    config: PgConfig,
    visibility_boundary: VisibilityBoundary,
) -> Result<PreparedGroup<WorkQueueStoreFactory>, AdapterError> {
    config.validate()?;
    let factory = WorkQueueStoreFactory {
        config,
        visibility_boundary,
    };
    PreparedGroup::new(
        WORK_QUEUE_STORE_GROUP_ID,
        &[WORK_QUEUE_STORE_BINDING],
        &[],
        factory,
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::bootstrap::Registry;
    use forge_work::work_queue::{register_service, WorkQueueConfig};
    use std::collections::BTreeSet;

    #[test]
    fn register_work_queue_store_composes_with_forge_work_service_without_io() {
        let mut bad = PgConfig::new("mission-control");
        bad.owner.clear();
        assert!(register_work_queue_store(bad, VisibilityBoundary::Internal).is_err());

        let cfg = PgConfig::new("mission-control");
        let work_cfg =
            WorkQueueConfig::new("mission-control", BTreeSet::from(["homelab".to_string()]));
        let frozen = Registry::new()
            .register(register_work_queue_store(cfg, VisibilityBoundary::Internal).unwrap())
            .unwrap()
            .register(register_service(work_cfg).unwrap())
            .unwrap()
            .freeze()
            .expect("PgWorkQueueStore + WorkQueueService must freeze cleanly");
        let (((), pg_factory), svc_factory) = frozen.into_factories();
        let store = pg_factory.create().unwrap();
        let service = svc_factory.build(store).unwrap();
        assert_eq!(service.owner_id(), "mission-control");
    }
}
