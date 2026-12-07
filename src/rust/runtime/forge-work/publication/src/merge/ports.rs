use serde_json::Value;

use crate::publication::delivery_stores::RequireLease;
use crate::publication::publication_clients::ProviderError;

pub trait MergeProviderPort: Send {
    fn prepare(&mut self, job: &Value) -> Result<Value, ProviderError>;
    fn validate_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError>;
    fn apply(
        &mut self,
        job: &Value,
        intent: &Value,
        require_lease: RequireLease,
    ) -> Result<(), ProviderError>;
    fn reconcile(&mut self, job: &Value, intent: &Value) -> Result<bool, ProviderError>;
    fn main_head(&mut self, job: &Value) -> Result<String, ProviderError>;
}

pub trait MergeSourceSyncPort: Send {
    fn synchronize(
        &mut self,
        job: &Value,
        intent: &Value,
        require_lease: RequireLease,
    ) -> Result<(), ProviderError>;
}

pub trait MergeNativeCiPort: Send {
    fn publication_job(&mut self, job: &Value) -> Result<Value, ProviderError>;
}

pub trait MergeRepairPort: Send {
    fn prepare(
        &mut self,
        job: &Value,
        current_main: &str,
        require_lease: RequireLease,
    ) -> Result<Value, ProviderError>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeReservation {
    pub agent_profile: String,
    pub branch_name: String,
    pub raw: Value,
}

pub trait MergeBranchPort: Send {
    fn persistent_enabled(&self) -> bool;
    fn verify_merge_owner(
        &mut self,
        job: &Value,
    ) -> Result<Option<MergeReservation>, ProviderError>;
    fn release(
        &mut self,
        reservation: &MergeReservation,
        release_reason: &str,
        remote_open_pr_confirmed_none: bool,
        merge_commit: Option<&str>,
    ) -> Result<Value, ProviderError>;
}
