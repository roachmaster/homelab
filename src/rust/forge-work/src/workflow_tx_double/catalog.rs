use serde_json::{json, Value};

use crate::canonical::{canonical_json, sha256_hex};
use crate::pinned_recipe::PinnedRecipe;
use crate::workflow::NATIVE_POLICY_DIGESTS;
use crate::workflow_policy::{
    CatalogProfile, NativePolicyMatcher, WorkflowCatalog,
};

pub(crate) struct SampleCatalog {
    pub author: String,
    pub reviewer: String,
}

pub(crate) fn build_recipe(mode: &str) -> PinnedRecipe {
    let val = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": mode,
        "policy_digest": NATIVE_POLICY_DIGESTS[0],
    });
    let dig = sha256_hex(canonical_json(&val).as_bytes());
    PinnedRecipe::parse(&val, &dig, &|_, _, _| true).unwrap()
}

impl WorkflowCatalog for SampleCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        if alias == self.author || alias == self.reviewer {
            Some(CatalogProfile {
                execution_enabled: true,
                backend: "codex".into(),
                model: "gpt-5".into(),
                backup_models: vec![],
                quota_handoff_profile: None,
            })
        } else {
            None
        }
    }
    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        _native: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        Some(build_recipe(mode))
    }
    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        _model: &str,
        _native: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        Some(build_recipe(mode))
    }
}

pub(crate) fn repair_policy_json() -> Value {
    json!({
        "max_rounds": 20,
        "max_stagnant_rounds": 20,
        "max_infrastructure_retries": 20,
    })
}
