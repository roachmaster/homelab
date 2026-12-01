use super::*;
use serde_json::json;

fn matches(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct Catalog;
impl WorkflowCatalog for Catalog {
    fn profile(&self, _alias: &str) -> Option<CatalogProfile> {
        Some(CatalogProfile {
            execution_enabled: true,
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
            backup_models: Vec::new(),
            quota_handoff_profile: None,
        })
    }
    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        recipe(mode, native)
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
}

fn recipe(
    mode: &str,
    native: &crate::workflow_policy::NativePolicyMatcher<'_>,
) -> Option<PinnedRecipe> {
    let document = json!({
        "version": 2, "backend": "codex", "model": "gpt-5",
        "resource_profile": "forge-coding-v10", "mode": mode,
        "generation_token_limit": null, "policy_digest": "a".repeat(64),
    });
    PinnedRecipe::parse(&document, "digest-x", native).ok()
}

fn snapshot(author: &str, reviewer: &str) -> Value {
    let entry = |mode: &str| {
        let parsed = recipe(mode, &matches).unwrap();
        json!({"recipe": parsed.to_dict(), "digest": parsed.digest})
    };
    let mut value = json!({
        "version": "forge-autonomy-v1",
        "author_profile": author,
        "reviewer_profile": reviewer,
        "max_plan_revisions": 20,
        "max_code_revisions": 20,
        "auto_merge": false,
        "merge_method": "merge",
        "repair_policy": {"max_rounds": 20, "max_stagnant_rounds": 20, "max_infrastructure_retries": 20},
        "recipes": {
            "author_plan": entry("plan"),
            "author_implement": entry("implement"),
            "reviewer_review": entry("review"),
        },
    });
    let digest = sha256_hex(canonical_json(&value).as_bytes());
    value["policy_digest"] = json!(digest);
    value
}

#[test]
fn frozen_roles_win_when_compatible() {
    let frozen = snapshot("codex-author", "codex-reviewer");
    let mut current = frozen.clone();
    current["author_profile"] = json!("other-author");
    // Re-seal current so it is intact on its own terms.
    let digest = {
        let mut rest = current.clone();
        rest.as_object_mut().unwrap().remove("policy_digest");
        sha256_hex(canonical_json(&rest).as_bytes())
    };
    current["policy_digest"] = json!(digest);
    let selected =
        compatible_snapshot(&frozen, &current, &frozen, &Catalog, &matches).expect("compatible");
    assert_eq!(selected["author_profile"], json!("codex-author"));
    assert_eq!(selected["reviewer_profile"], json!("codex-reviewer"));
}

#[test]
fn project_workflow_snapshot_freezes_recipes_and_digest() {
    let policy = ProjectWorkflowPolicy::new("codex-author", "codex-reviewer", 20, true).unwrap();
    let repair = json!({
        "max_rounds": 20, "max_stagnant_rounds": 20,
        "max_infrastructure_retries": 20, "required_hosted_checks": ["ci"],
    });
    let snapshot = policy.snapshot(&Catalog, &repair, &matches).unwrap();
    assert_eq!(snapshot["version"], json!("forge-autonomy-v1"));
    assert_eq!(snapshot["max_plan_revisions"], json!(20));
    assert_eq!(snapshot["max_code_revisions"], json!(20));
    assert_eq!(
        snapshot["repair_policy"]["required_hosted_checks"],
        json!(["ci"])
    );
    for key in ["author_plan", "author_implement", "reviewer_review"] {
        assert_eq!(snapshot["recipes"][key]["digest"], json!("digest-x"));
    }
    assert!(intact(&snapshot));
    assert!(ProjectWorkflowPolicy::new("same", "same", 20, true).is_err());
    assert!(ProjectWorkflowPolicy::new("a", "b", 21, true).is_err());
}

#[test]
fn tampered_snapshot_is_incompatible() {
    let frozen = snapshot("codex-author", "codex-reviewer");
    let mut current = frozen.clone();
    current["max_plan_revisions"] = json!(3);
    assert!(compatible_snapshot(&frozen, &current, &frozen, &Catalog, &matches).is_none());
}

#[test]
fn strict_provider_requires_budget_compatibility() {
    let frozen = snapshot("codex-author", "codex-reviewer");
    let provider = WorkflowPolicyProvider::new(STRICT_POLICY, &Catalog, &matches).unwrap();
    assert!(provider.select(&frozen, &frozen, &frozen).is_some());
}
