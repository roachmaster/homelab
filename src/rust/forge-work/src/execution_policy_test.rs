use super::*;
use serde_json::json;

fn matches(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct Catalog;
impl WorkflowCatalog for Catalog {
    fn profile(&self, _alias: &str) -> Option<crate::workflow_policy::CatalogProfile> {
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
        mode: &str,
        model: &str,
        native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        let document = json!({
            "version": 2, "backend": "antigravity", "model": model,
            "resource_profile": "forge-coding-agy-unattended-v1", "mode": mode,
            "generation_token_limit": null, "policy_digest": "a".repeat(64),
        });
        PinnedRecipe::parse(&document, "backup-digest", native).ok()
    }
}

fn snapshot() -> Value {
    let entry = |mode: &str| {
        json!({
            "recipe": {
                "version": 2, "backend": "antigravity", "model": "primary",
                "resource_profile": "forge-coding-agy-unattended-v1", "mode": mode,
                "generation_token_limit": null, "policy_digest": "a".repeat(64),
            },
            "digest": "primary-digest",
        })
    };
    json!({
        "author_profile": "agy-author",
        "recipes": {
            "author_plan": entry("plan"),
            "author_implement": entry("implement"),
            "reviewer_review": entry("review"),
        },
    })
}

#[test]
fn changed_snapshot_swaps_only_author_recipes() {
    let changed = changed_snapshot(&snapshot(), &Catalog, "backup", &matches).unwrap();
    assert_eq!(
        changed["recipes"]["author_plan"]["digest"],
        json!("backup-digest")
    );
    assert_eq!(
        changed["recipes"]["reviewer_review"]["digest"],
        json!("primary-digest")
    );
    assert!(changed["policy_digest"].as_str().unwrap().len() == 64);
}

#[test]
fn changed_snapshot_denies_non_agy() {
    let mut value = snapshot();
    value["recipes"]["author_plan"]["recipe"]["backend"] = json!("codex");
    assert_eq!(
        changed_snapshot(&value, &Catalog, "backup", &matches).unwrap_err(),
        WorkError::rejected(403, "denied")
    );
}

#[test]
fn dto_validation() {
    let id = Uuid::nil();
    assert!(ModelRoute::new("homelab", id, id, 1, id, "m", "key", "note").is_ok());
    assert!(ModelRoute::new("homelab", id, id, 0, id, "m", "key", "note").is_err());
    assert!(BinaryPinEvidence::new(
        id,
        id,
        1,
        id,
        &"a".repeat(64),
        "/opt/agy/1.2.3/agy",
        &"b".repeat(64),
        "1.2.3",
        &"c".repeat(64),
        &"d".repeat(64),
        "worker-1",
        id,
        "2026-11-27T10:00:00Z",
    )
    .is_ok());
    assert!(BinaryPinEvidence::new(
        id,
        id,
        1,
        id,
        &"a".repeat(64),
        "/opt/agy/9.9.9/agy",
        &"b".repeat(64),
        "1.2.3",
        &"c".repeat(64),
        &"d".repeat(64),
        "worker-1",
        id,
        "2026-11-27T10:00:00Z",
    )
    .is_err());
}
