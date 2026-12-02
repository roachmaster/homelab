use super::*;
use crate::execution_policy::{BINARY_PIN_FAILURE, BINARY_PIN_POLICY};
use crate::pinned_recipe::PinnedRecipe;
use crate::work_requests::ResumeRequest;
use crate::workflow_policy::CatalogProfile;
use crate::workflow_tx::WorkflowTx;

pub(super) fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

pub(super) struct StubCatalog {
    profiles: Vec<(String, CatalogProfile)>,
    bases: Vec<(String, Value)>,
}

impl WorkflowCatalog for StubCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile.clone())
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
        mode: &str,
        model: &str,
        native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        let base = self
            .bases
            .iter()
            .find(|(name, _)| name == mode)
            .map(|(_, recipe)| recipe.clone())?;
        let mut modified = base;
        modified["model"] = json!(model);
        let digest = sha256_canonical(&modified);
        PinnedRecipe::parse(&modified, &digest, native).ok()
    }
}

pub(super) struct StubFactory;

impl WorkflowTxFactory for StubFactory {
    fn run(
        &self,
        _read_only: bool,
        _body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        unimplemented!()
    }

    fn native_timeout_candidates(
        &self,
        _retry_events: bool,
        _native_digests: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
    }

    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        unimplemented!()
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

pub(super) fn agy_recipe(mode: &str, model: &str) -> Value {
    json!({
        "version": 2,
        "backend": "antigravity",
        "model": model,
        "resource_profile": "forge-coding-v10",
        "mode": mode,
        "generation_token_limit": null,
        "policy_digest": "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523",
    })
}

pub(super) fn snapshot() -> Value {
    let mut snapshot = json!({
        "author_profile": "agy-author",
        "reviewer_profile": "codex-reviewer",
        "recipes": {
            "author_plan": {"recipe": agy_recipe("plan", "gemini-primary"), "digest": "d-plan"},
            "author_implement": {"recipe": agy_recipe("implement", "gemini-primary"), "digest": "d-impl"},
            "reviewer_review": {"recipe": agy_recipe("review", "gemini-primary"), "digest": "d-rev"},
        },
    });
    let digest = sha256_canonical(&snapshot);
    snapshot["policy_digest"] = json!(digest);
    snapshot
}

pub(super) fn catalog() -> StubCatalog {
    StubCatalog {
        profiles: vec![(
            "agy-author".to_string(),
            CatalogProfile {
                execution_enabled: true,
                backend: "antigravity".to_string(),
                model: "gemini-primary".to_string(),
                backup_models: vec!["gemini-backup".to_string()],
                quota_handoff_profile: None,
            },
        )],
        bases: vec![
            ("plan".to_string(), agy_recipe("plan", "gemini-primary")),
            (
                "implement".to_string(),
                agy_recipe("implement", "gemini-primary"),
            ),
        ],
    }
}

pub(super) const QUOTA_SUMMARY: &str = "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=none error=aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80]";

#[test]
fn iso_format_matches_python() {
    assert_eq!(format_iso(0), "1970-01-01T00:00:00+00:00");
    assert_eq!(
        format_iso(951_825_600 * 1_000_000_000),
        "2000-02-29T12:00:00+00:00"
    );
    assert_eq!(
        format_iso(951_825_600 * 1_000_000_000 + 500_000_000),
        "2000-02-29T12:00:00.500000+00:00"
    );
}

#[test]
fn authorities_bind_task_mode_and_status() {
    let workflow_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let task = json!({
        "id": task_id.to_string(),
        "workflow_id": workflow_id.to_string(),
        "latest_attempt_id": attempt_id.to_string(),
        "revision": 3,
        "mode": "plan",
        "status": "quota_blocked",
    });
    let authority = BoundProviderModelAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 3,
    };
    assert!(authority.validate(&task, "provider_model_route").is_ok());
    assert_eq!(
        authority.validate(&task, "stopped_binary_pin"),
        Err(denied())
    );
    let mut failed = task.clone();
    failed["status"] = json!("awaiting_review");
    assert!(authority.validate(&failed, "provider_model_route").is_err());

    let pin = BoundBinaryPinAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 3,
    };
    let mut plan_failed = task.clone();
    plan_failed["status"] = json!("failed");
    assert!(pin.validate(&plan_failed, "stopped_binary_pin").is_ok());
    assert!(pin.validate(&task, "stopped_binary_pin").is_err());
}

#[test]
fn published_proof_gates_and_digests() {
    let command = ModelRoute::new(
        "homelab",
        Uuid::new_v4(),
        Uuid::new_v4(),
        3,
        Uuid::new_v4(),
        "gemini-backup",
        "provider-quota-x",
        "note",
    )
    .unwrap();
    let task = json!({"status": "quota_blocked", "agent_profile": "agy-author"});
    let attempt = json!({
        "outcome": "quota_blocked",
        "summary": QUOTA_SUMMARY,
        "pinned_recipe": {"backend": "antigravity"},
        "recipe_digest": "a".repeat(64),
    });
    let workflow = json!({"policy_digest": "b".repeat(64)});
    let evidence = PublishedQuotaProof
        .acquire(&command, &task, &attempt, &workflow, &catalog())
        .expect("evidence");
    assert_eq!(evidence.recipe_digest, "a".repeat(64));
    assert_eq!(
        evidence.error_sha256,
        "aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80"
    );
    assert_eq!(
        evidence.source_config_sha256,
        sha256_canonical(&json!({
            "primary": "gemini-primary",
            "backups": ["gemini-backup"],
            "policy": "b".repeat(64),
        }))
    );
    assert!(PublishedQuotaProof.published());

    let mut wrong_backend = attempt.clone();
    wrong_backend["pinned_recipe"] = json!({"backend": "codex"});
    assert_eq!(
        PublishedQuotaProof.acquire(&command, &task, &wrong_backend, &workflow, &catalog()),
        Err(mismatch())
    );
    let mut wrong_outcome = attempt.clone();
    wrong_outcome["outcome"] = json!("failed");
    assert_eq!(
        PublishedQuotaProof.acquire(&command, &task, &wrong_outcome, &workflow, &catalog()),
        Err(mismatch())
    );
}

#[test]
fn provider_handles_quota_rule() {
    let provider = ExecutionPolicyProvider::new(
        Box::new(catalog()),
        Box::new(StubFactory),
        Box::new(native),
        "owner".to_string(),
        Box::new(NoAuthorHandoff),
    );
    let workflow = json!({"snapshot": {"author_profile": "agy-author"}});
    let task = json!({
        "agent_profile": "agy-author",
        "mode": "plan",
        "workflow_review_id": null,
        "attempt_outcome": "quota_blocked",
        "attempt_summary": QUOTA_SUMMARY,
    });
    assert!(provider.handles_quota(&workflow, &task));
    let mut no_summary = task.clone();
    no_summary["attempt_summary"] = Value::Null;
    assert!(!provider.handles_quota(&workflow, &no_summary));
    let mut review_mode = task.clone();
    review_mode["mode"] = json!("review");
    assert!(!provider.handles_quota(&workflow, &review_mode));
    let mut other_profile = task.clone();
    other_profile["agent_profile"] = json!("codex-author");
    assert!(!provider.handles_quota(&workflow, &other_profile));
}

#[test]
fn model_snapshot_validation() {
    let snapshot = snapshot();
    let workflow_id = Uuid::new_v4();
    let workflow = json!({
        "workflow_id": workflow_id.to_string(),
        "project_alias": "homelab",
        "policy_digest": snapshot["policy_digest"],
        "snapshot": snapshot,
    });
    // No route recorded: the original snapshot stands.
    assert_eq!(
        model_snapshot_from(&[], &workflow, &catalog(), &native, "owner").unwrap(),
        workflow["snapshot"]
    );
    // Two recorded routes are a reconcile signal.
    let row = json!({"source_key": "x", "intent": {}, "finish_receipt": {}});
    assert_eq!(
        model_snapshot_from(&[row.clone(), row], &workflow, &catalog(), &native, "owner"),
        Err(reconcile_required())
    );
    // A fully bound route yields the changed snapshot.
    let expected =
        changed_snapshot(&workflow["snapshot"], &catalog(), "gemini-backup", &native).unwrap();
    let attempt_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let intent = json!({
        "policy": MODEL_ROUTE_POLICY,
        "workflow_id": workflow_id.to_string(),
        "owner": "owner",
        "project_alias": "homelab",
        "original_snapshot_sha256": workflow["policy_digest"],
        "effective_snapshot": expected,
        "source_attempt_id": attempt_id.to_string(),
        "task_id": task_id.to_string(),
        "model": "gemini-backup",
    });
    let row = json!({
        "source_key": format!("{MODEL_ROUTE_PREFIX}{attempt_id}"),
        "intent": intent,
        "finish_receipt": {
            "status": "provider_model_routed",
            "intent_sha256": sha256_canonical(&intent),
            "receipt": {"status": "queued", "task_id": task_id.to_string()},
        },
    });
    assert_eq!(
        model_snapshot_from(
            std::slice::from_ref(&row),
            &workflow,
            &catalog(),
            &native,
            "owner"
        )
        .unwrap(),
        expected
    );
    // A tampered finish digest breaks the binding.
    let mut tampered = row.clone();
    tampered["finish_receipt"]["intent_sha256"] = json!("0".repeat(64));
    assert_eq!(
        model_snapshot_from(&[tampered], &workflow, &catalog(), &native, "owner"),
        Err(reconcile_required())
    );
}

use crate::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use crate::retry_events::{RetryEvents, RetryScope};
use crate::work_actors::Actor;
use crate::workflow::{CoordinatorConfig, WorkflowDecisionPort};
use crate::workflow_policy::ProjectWorkflowPolicy;
use std::{cell::RefCell, rc::Rc};

mod fake_tx;
mod scenarios;
