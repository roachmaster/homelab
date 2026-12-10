//! Effect-free `PreparedGroup` registrars for `PgKernelStore` and `PgKernelOutbox`.

use crate::config::PgConfig;
use crate::dao::kernel_outbox::PgKernelOutbox;
use crate::dao::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use forge_work::kernel::VisibilityBoundary;

pub const KERNEL_STORE_GROUP_ID: &str = "forge.pg.kernel_store";
pub const KERNEL_STORE_BINDING: &str = "forge.work.kernel_store";
pub const KERNEL_OUTBOX_GROUP_ID: &str = "forge.pg.kernel_outbox";
pub const KERNEL_OUTBOX_BINDING: &str = "forge.work.kernel_outbox";

/// Factory producing `PgKernelStore` instances after `Registry::freeze()`.
#[derive(Clone, Debug)]
pub struct KernelStoreFactory {
    config: PgConfig,
    visibility_boundary: VisibilityBoundary,
}

impl KernelStoreFactory {
    pub fn config(&self) -> &PgConfig {
        &self.config
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }
}

impl Factory<PgKernelStore> for KernelStoreFactory {
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<PgKernelStore, Self::Error> {
        Ok(PgKernelStore::new(
            self.config.clone(),
            self.visibility_boundary,
        ))
    }
}

/// Factory producing `PgKernelOutbox` instances for `forge-event-relay`.
#[derive(Clone, Debug)]
pub struct KernelOutboxFactory {
    config: PgConfig,
}

impl KernelOutboxFactory {
    pub fn config(&self) -> &PgConfig {
        &self.config
    }
}

impl Factory<PgKernelOutbox> for KernelOutboxFactory {
    type Error = std::convert::Infallible;

    fn create(&self) -> Result<PgKernelOutbox, Self::Error> {
        Ok(PgKernelOutbox::new(self.config.clone()))
    }
}

/// Stage `KernelStoreFactory` in a `PreparedGroup` after validating `PgConfig` (zero I/O).
pub fn register_kernel_store(
    config: PgConfig,
    visibility_boundary: VisibilityBoundary,
) -> Result<PreparedGroup<KernelStoreFactory>, AdapterError> {
    config.validate()?;
    let factory = KernelStoreFactory {
        config,
        visibility_boundary,
    };
    PreparedGroup::new(KERNEL_STORE_GROUP_ID, &[KERNEL_STORE_BINDING], &[], factory)
        .map_err(Into::into)
}

/// Stage `KernelOutboxFactory` in a `PreparedGroup` after validating `PgConfig` (zero I/O).
pub fn register_kernel_outbox(
    config: PgConfig,
) -> Result<PreparedGroup<KernelOutboxFactory>, AdapterError> {
    config.validate()?;
    let factory = KernelOutboxFactory { config };
    PreparedGroup::new(
        KERNEL_OUTBOX_GROUP_ID,
        &[KERNEL_OUTBOX_BINDING],
        &[],
        factory,
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::bootstrap::{RegistrationError, Registry};
    use forge_core::provider::{InstanceProvider, Singleton};

    #[test]
    fn register_kernel_store_and_outbox_freeze_acquire_and_reject_invalid_or_duplicate() {
        let mut bad_cfg = PgConfig::new("mission-control");
        bad_cfg.owner.clear();
        assert!(register_kernel_store(bad_cfg.clone(), VisibilityBoundary::Internal).is_err());
        assert!(register_kernel_outbox(bad_cfg).is_err());

        let cfg = PgConfig::new("mission-control");
        let reg = Registry::new()
            .register(register_kernel_store(cfg.clone(), VisibilityBoundary::External).unwrap())
            .unwrap()
            .register(register_kernel_outbox(cfg.clone()).unwrap())
            .unwrap();
        let dup = reg
            .register(register_kernel_store(cfg, VisibilityBoundary::Internal).unwrap())
            .expect_err("duplicate group must reject");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(KERNEL_STORE_GROUP_ID.into())
        );

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.pg.kernel_conflict", &[KERNEL_STORE_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding must reject");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: KERNEL_STORE_BINDING.into(),
                owner: KERNEL_STORE_GROUP_ID.into(),
            }
        );

        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        let (((), store_factory), outbox_factory) = frozen.into_factories();
        let singleton = Singleton::new(store_factory.create().unwrap());
        let store = singleton.acquire().unwrap();
        assert_eq!(store.owner_id(), "mission-control");
        assert_eq!(store.visibility_boundary(), VisibilityBoundary::External);

        let outbox = outbox_factory.create().unwrap();
        assert_eq!(outbox.owner_id(), "mission-control");
    }
}
