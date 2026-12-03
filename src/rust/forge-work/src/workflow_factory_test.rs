use super::*;
use crate::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::work_requests::ResumeRequest;
use crate::workflow_policy::CatalogProfile;
use crate::workflow_tx::WorkflowTx;
use serde_json::{json, Value};
use uuid::Uuid;

struct NoCatalog;
impl WorkflowCatalog for NoCatalog {
    fn profile(&self, _alias: &str) -> Option<CatalogProfile> {
        None
    }
    fn resolve(
        &self,
        _alias: &str,
        _mode: &str,
        _native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        None
    }
    fn resolve_backup(
        &self,
        _alias: &str,
        _mode: &str,
        _model: &str,
        _native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        None
    }
    fn resolve_handoff(
        &self,
        _alias: &str,
        _mode: &str,
        _native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<(String, PinnedRecipe)> {
        None
    }
}

struct NoTx;
impl WorkflowTxFactory for NoTx {
    fn run(
        &self,
        _read_only: bool,
        _body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        Ok(Value::Null)
    }
    fn native_timeout_candidates(
        &self,
        _retry_events: bool,
        _digests: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn handoff_candidates(
        &self,
        _profiles: &[String],
        _position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn handoff_available(&self) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
    fn feedback_recovery_candidates(&self, _summaries: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
}

struct NoDecisions;
impl WorkflowDecisionPort for NoDecisions {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume(&self, _request: &ResumeRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_corrected(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::reviewer_correction::BoundReviewerCorrectionAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_native_retry(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::workflow_ingress::BoundNativeRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_plan_lineage(
        &self,
        _request: &ResumeRequest,
        _authority: &crate::plan_lineage::BoundPlanLineageAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_preparation(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::workflow_ingress::BoundPreparationRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_owner(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::owner_reverification::BoundOwnerVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_postfix(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &crate::native_ci_postfix::BoundPostfixVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn handoff_author(
        &self,
        _command: &crate::operator_dtos::AuthorHandoff,
        _target_profile: &str,
        _recipe: &PinnedRecipe,
        _workspace_digest: Option<&str>,
        _authority: &crate::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
}

fn config() -> CoordinatorConfig {
    CoordinatorConfig {
        owner: "owner-1".to_string(),
        allowed_projects: vec!["homelab".to_string()],
        allowed_modes: vec!["plan".to_string()],
        max_pending: 8,
        profiles: Vec::new(),
        project_workflows: Vec::new(),
        repair_policy: json!({}),
        workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
    }
}

#[test]
fn factory_composes_store_and_coordinator() {
    let store = WorkflowStoreFactory {
        config: config(),
        catalog: Box::new(NoCatalog),
        tx_factory: Box::new(NoTx),
        decisions: Box::new(NoDecisions),
        native_policy_matches: Box::new(|_, _, _| false),
        retry_events_enabled: true,
        execution_policy: None,
    }
    .create();
    let coordinator = WorkflowCoordinatorFactory {
        store,
        worker_id: "worker-1".to_string(),
        interval_seconds: 5,
        external_maintenance: None,
        external_workflow: None,
        delivery_repair: None,
    }
    .create();
    assert_eq!(coordinator.worker_id, "worker-1");
    assert_eq!(coordinator.interval_seconds, 5);
}
