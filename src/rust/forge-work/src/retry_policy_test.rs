use super::*;
use serde_json::json;

fn snapshot(budget: i64, role: &str) -> Value {
    let mut doc = json!({
        "max_plan_revisions": budget,
        "max_code_revisions": budget,
        "author_profile": role,
        "repair_policy": {
            "max_rounds": budget,
            "max_stagnant_rounds": budget,
            "max_infrastructure_retries": budget,
            "version": "forge-repair-v1",
            "required_hosted_checks": ["make-ci"],
        },
    });
    let digest = sha256_hex(canonical_json(&doc).as_bytes());
    doc.as_object_mut()
        .unwrap()
        .insert("policy_digest".into(), json!(digest));
    doc
}

#[test]
fn budget_widening_only() {
    let frozen = snapshot(5, "codex-author");
    assert!(budget_compatible_snapshot(
        &frozen,
        &snapshot(9, "codex-author")
    ));
    assert!(!budget_compatible_snapshot(
        &frozen,
        &snapshot(4, "codex-author")
    ));
    assert!(!budget_compatible_snapshot(
        &frozen,
        &snapshot(9, "other-author")
    ));
    assert_eq!(
        effective_limit(&frozen, "max_plan_revisions", None).unwrap(),
        5
    );
    assert_eq!(
        effective_limit(
            &frozen,
            "max_plan_revisions",
            Some(&snapshot(9, "codex-author"))
        )
        .unwrap(),
        9
    );
    assert!(effective_limit(&frozen, "bogus", None).is_err());
}

#[test]
fn repair_policy_compatibility() {
    let frozen = json!({
        "max_rounds": 5, "max_stagnant_rounds": 5, "max_infrastructure_retries": 5,
        "version": "forge-repair-v1", "required_hosted_checks": ["make-ci"],
    });
    let wider = json!({
        "max_rounds": 8, "max_stagnant_rounds": 5, "max_infrastructure_retries": 5,
        "version": "forge-repair-v1", "required_hosted_checks": ["make-ci"],
    });
    assert!(budget_compatible_repair_policy(&frozen, &wider));
    assert!(effective_repair_policy(&frozen, &wider).is_ok());
    let changed_checks = json!({
        "max_rounds": 8, "max_stagnant_rounds": 5, "max_infrastructure_retries": 5,
        "version": "forge-repair-v1", "required_hosted_checks": ["other"],
    });
    assert!(!budget_compatible_repair_policy(&frozen, &changed_checks));
}
