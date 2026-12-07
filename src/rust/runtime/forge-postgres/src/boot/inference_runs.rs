//! Selects the transaction client for the standalone inference manager.

use crate::dao::inference_runs::InferenceRunsDao;
use crate::manager::strategies::inference_runs::InferenceRunsManager;
use crate::PgConfig;

pub(crate) fn inference_runs(pg: &PgConfig) -> InferenceRunsManager {
    let dao = InferenceRunsDao::new(super::native_transactions(pg.clone()));
    InferenceRunsManager::new(dao)
}
