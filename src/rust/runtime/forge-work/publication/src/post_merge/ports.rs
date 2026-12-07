use std::path::PathBuf;

use serde_json::Value;

use crate::publication::delivery_stores::{RequireLease, StageEvidencePort};
use crate::publication::publication_clients::ProviderError;

pub trait PostMergeProviderPort: Send {
    fn prepare(
        &mut self,
        job: &Value,
        require_start_lease: RequireLease,
    ) -> Result<Value, ProviderError>;
    fn verify(
        &mut self,
        job: &Value,
        request: &Value,
        require_start_lease: RequireLease,
    ) -> Result<Value, ProviderError>;
    fn cancel(
        &mut self,
        job: &Value,
        request: &Value,
        require_lease: RequireLease,
    ) -> Result<Value, ProviderError>;
}

/// Where the worker reads full post-merge receipts/logs and
/// where stage evidence lands (the provider's delivery
/// config + the raw store capability in Python).
pub struct StageEvidenceContext {
    pub results_root: Option<PathBuf>,
    pub job_name: String,
    pub port: Box<dyn StageEvidencePort>,
}
