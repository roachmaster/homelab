//! Work manager construction from the selected transaction provider.

use super::BootError;
use crate::config::PgConfig;
use crate::io_client::TransactionClient;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use forge_core::provider::Factory;
use forge_work::{work_config::WorkApiConfig, WorkError};
use serde_json::Value;
use std::sync::Arc;

/// Repeatable `Factory` for `PgWorkStore`.
#[derive(Clone, Debug)]
pub struct WorkStoreFactory {
    pub(super) config: PgConfig,
    pub(super) allowed_projects: Vec<String>,
    pub(super) max_pending: i64,
    pub(super) repair_policy: ReviewPolicy,
}

impl WorkStoreFactory {
    pub(crate) fn for_work_config(
        config: PgConfig,
        allowed_projects: Vec<String>,
        max_pending: i64,
        repair_policy: ReviewPolicy,
    ) -> Self {
        Self {
            config,
            allowed_projects,
            max_pending,
            repair_policy,
        }
    }

    /// Binds a preselected transaction provider to the same work DAO.
    pub fn create_with_transactions(
        &self,
        transactions: std::sync::Arc<dyn crate::io_client::TransactionClient>,
    ) -> PgWorkStore {
        PgWorkStore::new(
            transactions,
            self.config.owner.clone(),
            self.allowed_projects.clone(),
            self.max_pending,
            self.repair_policy.clone(),
        )
    }
}

impl Factory<PgWorkStore> for WorkStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgWorkStore, Self::Error> {
        Ok(self
            .create_with_transactions(super::native_transactions(self.config.clone()))
            .with_kernel_dual_write(true))
    }
}

fn review_policy(config: &WorkApiConfig) -> ReviewPolicy {
    let policy = &config.repair_policy;
    let text = |key: &str| {
        policy
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = |key: &str| policy.get(key).and_then(Value::as_i64).unwrap_or(20);
    ReviewPolicy {
        version: text("version"),
        max_rounds: number("max_rounds"),
        max_stagnant_rounds: number("max_stagnant_rounds"),
        max_infrastructure_retries: number("max_infrastructure_retries"),
        required_hosted_checks: policy
            .get("required_hosted_checks")
            .and_then(Value::as_array)
            .map(|checks| {
                checks
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(all(test, feature = "test-support"))]
pub(crate) fn pg_work_store(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<PgWorkStore, WorkError> {
    Ok(
        pg_work_store_with_transactions(config, pg, super::native_transactions(pg.clone()))?
            .with_kernel_dual_write(true),
    )
}

pub(super) fn pg_work_store_with_transactions(
    config: &WorkApiConfig,
    pg: &PgConfig,
    transactions: Arc<dyn TransactionClient>,
) -> Result<PgWorkStore, WorkError> {
    WorkStoreFactory::for_work_config(
        pg.clone(),
        config.allowed_projects.clone(),
        config.max_pending,
        review_policy(config),
    )
    .create_with_transactions(transactions)
    .with_delivery_enabled(config.delivery_enabled)
    .with_recipe_catalog(config)
}

#[cfg(test)]
#[path = "tests/work_store.rs"]
mod tests;
