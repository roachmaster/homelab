use super::*;

struct FakeCatalog;

impl RecipeCatalog for FakeCatalog {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        let external = profile == "agy-primary";
        Ok(ResolvedRecipe {
            resource_profile: if external {
                EXTERNAL_POLICY_ID.to_string()
            } else {
                "forge-coding-v10".to_string()
            },
            policy_digest: "d".repeat(64),
            backend: if mode == "review" { "codex" } else { "muse" }.to_string(),
            document: json!({"profile": profile, "mode": mode}),
            digest: "e".repeat(64),
        })
    }
}

#[test]
fn optional_external_policy_defaults_are_typed_and_do_not_panic() {
    let policy = json!({"author_profile":"muse-db-primary","reviewer_profile":"codex-primary"});
    assert!(ExternalWorkflowPolicy::from_value(&policy).is_ok());
    for field in ["auto_merge", "merge_method", "version"] {
        let mut bad = policy.clone();
        bad[field] = json!(42);
        assert!(ExternalWorkflowPolicy::from_value(&bad).is_err());
    }
    assert!(ExternalWorkflowPolicy::from_value(&json!({})).is_err());
}

#[test]
fn snapshot_binds_recipes_and_digest() {
    let native = NativePolicyRef {
        policy_id: "forge-coding-v10".to_string(),
        policy_digest: "d".repeat(64),
    };
    let policy = ExternalWorkflowPolicy::new(
        "agy-primary",
        "codex-primary",
        20,
        20,
        true,
        "merge",
        EXTERNAL_AUTONOMY_VERSION,
    )
    .unwrap();
    let snapshot = policy.snapshot(&FakeCatalog, &native).unwrap();
    assert_eq!(
        snapshot["recipes"]["author_plan"]["digest"],
        json!("e".repeat(64))
    );
    assert_eq!(snapshot["policy_digest"].as_str().unwrap().len(), 64);
    let summary = policy.summary(&FakeCatalog, &native).unwrap();
    assert_eq!(summary["author_profile"], json!("agy-primary"));
    // Same-profile author/reviewer is not a delegation.
    assert!(ExternalWorkflowPolicy::new(
        "agy-primary",
        "agy-primary",
        20,
        20,
        true,
        "merge",
        EXTERNAL_AUTONOMY_VERSION,
    )
    .is_err());
}
