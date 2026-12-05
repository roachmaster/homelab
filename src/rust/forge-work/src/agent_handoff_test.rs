use super::*;
use crate::workflow_policy::CatalogProfile;

struct HandoffCatalog;

fn agy_recipe(mode: &str) -> PinnedRecipe {
    let doc = json!({
        "version": 2, "backend": "antigravity", "model": "gemini-x",
        "resource_profile": "forge-native-v1", "mode": mode,
        "generation_token_limit": null, "policy_digest": "a".repeat(64),
    });
    let digest = sha256_canonical(&doc);
    PinnedRecipe::parse(&doc, &digest, &native).expect("recipe")
}

fn codex_recipe(mode: &str) -> PinnedRecipe {
    let doc = json!({
        "version": 2, "backend": "codex", "model": "gpt-x",
        "resource_profile": "forge-native-v1", "mode": mode,
        "generation_token_limit": null, "policy_digest": "b".repeat(64),
    });
    let digest = sha256_canonical(&doc);
    PinnedRecipe::parse(&doc, &digest, &native).expect("recipe")
}

impl WorkflowCatalog for HandoffCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        let handoff = (alias == "agy-author").then(|| "codex-author".to_string());
        Some(CatalogProfile {
            execution_enabled: true,
            backend: "antigravity".to_string(),
            model: "gemini-x".to_string(),
            backup_models: Vec::new(),
            quota_handoff_profile: handoff,
        })
    }

    fn resolve(
        &self,
        alias: &str,
        mode: &str,
        _native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        if alias == "codex-author" {
            Some(codex_recipe(mode))
        } else {
            Some(agy_recipe(mode))
        }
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

fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

fn snapshot() -> Value {
    let plan = agy_recipe("plan");
    let implement = agy_recipe("implement");
    let review = codex_recipe("review");
    let mut doc = json!({
        "author_profile": "agy-author",
        "reviewer_profile": "codex-reviewer",
        "recipes": {
            "author_plan": {"recipe": plan.to_dict(), "digest": plan.digest},
            "author_implement": {"recipe": implement.to_dict(), "digest": implement.digest},
            "reviewer_review": {"recipe": review.to_dict(), "digest": review.digest},
        },
    });
    doc["policy_digest"] = json!(sha256_canonical(&doc));
    doc
}

#[test]
fn changed_snapshot_delegates_author_only() {
    let source = snapshot();
    let selected = handoff_changed_snapshot(&source, &HandoffCatalog, &native).expect("selected");
    assert_eq!(selected["author_profile"], json!("codex-author"));
    assert_eq!(selected["reviewer_profile"], json!("codex-reviewer"));
    assert_eq!(
        selected["recipes"]["author_plan"]["recipe"]["backend"],
        json!("codex")
    );
    // The frozen digest covers the substituted document.
    let mut rest = selected.clone();
    let digest = rest
        .as_object_mut()
        .unwrap()
        .remove("policy_digest")
        .unwrap();
    assert_eq!(digest.as_str().unwrap(), sha256_canonical(&rest));
}

#[test]
fn authority_binding() {
    let workflow_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let authority = BoundAuthorHandoffAuthority {
        workflow_id,
        task_id,
        source_attempt_id: None,
        revision: 3,
        source_status: "queued".to_string(),
        target_profile: "codex-author".to_string(),
        recipe_digest: "d".repeat(64),
        workspace_digest: None,
    };
    let task = json!({
        "workflow_id": workflow_id.to_string(),
        "id": task_id.to_string(),
        "revision": 3,
        "latest_attempt_id": null,
        "status": "queued",
        "mode": "plan",
    });
    assert!(authority.validate(&task, "author_handoff").is_ok());
    assert!(authority.validate(&task, "resume").is_err());
    let mut moved = task.clone();
    moved["revision"] = json!(4);
    assert!(authority.validate(&moved, "author_handoff").is_err());
}

#[test]
fn handoff_compares_absolute_receipt_instants_and_requires_a_named_stopped_writer() {
    let attempt = json!({"phase":"stopped","unit_name":"fixture.service","reservation_active":false,
        "started_at":"2026-11-27T09:00:00+02:00","finished_at":"2026-11-27T09:00:05+02:00",
        "published_at":"2026-11-27T07:00:06Z", "lease_expires_at":null});
    let receipt = json!({"created_at":"2026-11-27T07:00:06Z","stop_proof":{
        "checked_at":"2026-11-27T07:00:05Z","unit_name":"fixture.service","source":"systemd","scope_stopped":true}});
    let now = parse_ts("2026-11-27T07:00:07Z");
    assert!(stop_receipt_matches(&attempt, &receipt, now));
    assert!(!stop_receipt_matches(&attempt, &receipt, None));
    for (path, value) in [
        ("/created_at", json!("2026-11-27T10:00:00+03:00")),
        ("/created_at", Value::Null),
        ("/stop_proof/checked_at", json!("2026-11-27T07:00:08Z")),
        ("/stop_proof/unit_name", json!("other.service")),
        ("/stop_proof/source", json!("other")),
        ("/stop_proof/scope_stopped", json!(false)),
    ] {
        let mut changed = receipt.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(!stop_receipt_matches(&attempt, &changed, now), "{path}");
    }
    for (field, value) in [
        ("phase", json!("running")),
        ("reservation_active", Value::Null),
        ("lease_expires_at", json!("2026-11-27T08:00:00Z")),
        ("unit_name", Value::Null),
    ] {
        let mut changed = attempt.clone();
        changed[field] = value;
        assert!(!stop_receipt_matches(&changed, &receipt, now), "{field}");
    }
}

#[test]
fn malformed_attempt_id_cannot_authorize_an_unstarted_task() {
    assert!(attempt_matches(&json!({"latest_attempt_id":null}), None));
    assert!(!attempt_matches(&json!({}), None));
    assert!(!attempt_matches(
        &json!({"latest_attempt_id":"invalid"}),
        None
    ));
    let id = Uuid::new_v4();
    assert!(!attempt_matches(
        &json!({"latest_attempt_id":id.to_string()}),
        None
    ));
    assert!(!attempt_matches(
        &json!({"latest_attempt_id":null}),
        Some(id)
    ));
    assert!(attempt_matches(
        &json!({"latest_attempt_id":id.to_string()}),
        Some(id)
    ));
}
