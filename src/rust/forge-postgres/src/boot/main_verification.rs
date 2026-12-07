//! Select the durable main-verification store once for the publication host and its components.
use super::publication_composition::provider_string;
use crate::delivery_workers_adapter::PgDeliveryWorkers;
use forge_work::publication::{
    delivery_stores::{DeliveryStorePort, DeliveryVerificationStore, PostMergeStorePort},
    post_merge::{PostMergeProviderPort, PostMergeWorker, StageEvidenceContext},
    publication_config::PublicationConfig,
};
use std::sync::{atomic::AtomicBool, Arc};

/// Check schema and scoped grant before constructing any verification transport.
pub fn require_main_verification(
    config: &PublicationConfig,
    store: &PgDeliveryWorkers,
) -> Result<(), String> {
    let available = if config.delivery_enabled {
        store.delivery_available(&config.worker.owner)
    } else {
        store.post_merge_available(&config.worker.owner)
    }
    .map_err(provider_string)?;
    if available {
        Ok(())
    } else {
        Err("Post-merge schema and scoped worker grant must be provisioned".into())
    }
}

/// Bind a verifier to the same durable queue that observed the source. The stage sink is optional.
pub fn build_main_verification(
    config: &PublicationConfig,
    store: Arc<PgDeliveryWorkers>,
    provider: Box<dyn PostMergeProviderPort>,
    stage: Option<StageEvidenceContext>,
    stop: Arc<AtomicBool>,
) -> Result<PostMergeWorker, String> {
    let store: Arc<dyn PostMergeStorePort> = if config.delivery_enabled {
        Arc::new(DeliveryVerificationStore { store })
    } else {
        store
    };
    let mut worker = PostMergeWorker::new(config.clone(), store, provider)?;
    worker.stage_evidence = stage;
    worker.stop = stop;
    Ok(worker)
}
