use super::*;

fn uuid(n: u8) -> String {
    format!("{n:08x}-0000-0000-0000-000000000000")
}

fn plan_target() -> Value {
    let source = "the plan text";
    json!({
        "version": 1,
        "workflow_id": uuid(1),
        "workflow_review_id": uuid(2),
        "policy_digest": "a".repeat(64),
        "target_kind": "plan",
        "reviewer_task_id": uuid(3),
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "source_task_id": uuid(4),
        "source_attempt_id": uuid(5),
        "source_result_sha256": sha256_hex(source.as_bytes()),
        "source_revision": 1,
        "base_revision": "b".repeat(40),
        "plan_revision": 0,
        "plan_decision_id": null,
        "review_id": null,
        "candidate_commit": null,
        "gate_manifest_sha256": null,
        "workspace_digest": null,
        "integration_base": null,
        "source_text": source,
        "request_prompt": "review it",
        "acceptance_criteria": "",
        "findings": [],
        "verification": null,
        "approved_plan": null,
    })
}

fn code_target() -> Value {
    let mut target = plan_target();
    let candidate = "c".repeat(40);
    let plan_content = "the approved plan";
    target["target_kind"] = json!("code");
    target["base_revision"] = json!(candidate);
    target["plan_decision_id"] = json!(uuid(6));
    target["review_id"] = json!(uuid(7));
    target["candidate_commit"] = json!(candidate);
    target["gate_manifest_sha256"] = json!("d".repeat(64));
    target["workspace_digest"] = json!("e".repeat(64));
    target["integration_base"] = json!("f".repeat(40));
    target["verification"] = json!({
        "checks_passed": true,
        "toolchain": "stable",
        "checks": [{"check_id": "make-ci", "status": "passed", "head_sha": candidate}],
    });
    target["approved_plan"] = json!({
        "attempt_id": uuid(8),
        "sha256": sha256_hex(plan_content.as_bytes()),
        "content": plan_content,
    });
    target["findings"] = json!([{
        "finding_id": "f1", "category": "source", "summary": "a bug",
    }]);
    target
}

fn admitted(target: &Value) -> (Vec<u8>, String, Value) {
    let raw = serde_json::to_string(target).unwrap().into_bytes();
    let sha = sha256_hex(&raw);
    let parsed = parse_review_target(&raw, &sha).unwrap();
    (raw, sha, parsed)
}

fn verdict(target: &Value, sha: &str, decision: &str) -> Value {
    json!({
        "version": 1,
        "workflow_id": target["workflow_id"],
        "workflow_review_id": target["workflow_review_id"],
        "target_kind": target["target_kind"],
        "source_task_id": target["source_task_id"],
        "source_attempt_id": target["source_attempt_id"],
        "source_result_sha256": target["source_result_sha256"],
        "source_revision": target["source_revision"],
        "context_sha256": sha,
        "decision": decision,
        "summary": "looks right",
        "findings": [],
        "attested_finding_ids": [],
    })
}

#[test]
fn plan_target_validates_and_parses() {
    let target = plan_target();
    assert!(validate_review_target(&target).is_ok());
    let (_, _, parsed) = admitted(&target);
    assert_eq!(parsed["_context_sha256"].as_str().unwrap().len(), 64);
    // A plan target carrying code fields is refused.
    let mut bad = plan_target();
    bad["review_id"] = json!(uuid(9));
    let error = validate_review_target(&bad).unwrap_err();
    assert_eq!(error.check.as_deref(), Some("target.plan_nulls"));
}

#[test]
fn target_hash_and_duplicate_key_are_refused() {
    let target = plan_target();
    let raw = serde_json::to_string(&target).unwrap().into_bytes();
    let error = parse_review_target(&raw, &"0".repeat(64)).unwrap_err();
    assert_eq!(error.check.as_deref(), Some("target.hash"));
    let dup = br#"{"version": 1, "version": 1}"#;
    let sha = sha256_hex(dup);
    let error = parse_review_target(dup, &sha).unwrap_err();
    assert_eq!(error.check.as_deref(), Some("artifact.json_duplicate_key"));
}

#[test]
fn code_verdict_attestation_rules() {
    let target = code_target();
    let (_, sha, parsed) = admitted(&target);
    // Approve with the open finding attested: live-valid.
    let mut v = verdict(&target, &sha, "approve");
    v["attested_finding_ids"] = json!(["f1"]);
    let raw = serde_json::to_string(&v).unwrap();
    assert!(validate_live_review_verdict(raw.as_bytes(), &parsed).is_ok());
    // Approve without attesting: parsed, but not live-closed.
    let v = verdict(&target, &sha, "approve");
    let raw = serde_json::to_string(&v).unwrap();
    assert!(parse_review_verdict(raw.as_bytes(), &parsed).is_ok());
    let error = validate_live_review_verdict(raw.as_bytes(), &parsed).unwrap_err();
    let incomplete = error.incomplete.expect("incomplete approval");
    assert_eq!(incomplete.missing_finding_ids, vec!["f1".to_string()]);
    // Attesting on a revise is out of scope.
    let mut v = verdict(&target, &sha, "revise");
    v["attested_finding_ids"] = json!(["f1"]);
    v["findings"] = json!([{"finding_id": "f2", "category": "correctness", "summary": "wrong"}]);
    let raw = serde_json::to_string(&v).unwrap();
    let error = parse_review_verdict(raw.as_bytes(), &parsed).unwrap_err();
    assert_eq!(error.check.as_deref(), Some("verdict.attested.scope"));
}

#[test]
fn correctness_alias_normalizes_and_context_defect_classifies() {
    let target = code_target();
    let (_, sha, parsed) = admitted(&target);
    let mut v = verdict(&target, &sha, "revise");
    v["findings"] = json!([{"finding_id": "f2", "category": "correctness", "summary": "wrong"}]);
    let raw = serde_json::to_string(&v).unwrap();
    let parsed_verdict = parse_review_verdict(raw.as_bytes(), &parsed).unwrap();
    assert_eq!(parsed_verdict["findings"][0]["category"], json!("source"));
    // A wrong context digest alone is a classifiable defect.
    let mut v = verdict(&target, &sha, "revise");
    v["context_sha256"] = json!("0".repeat(64));
    v["findings"] = json!([{"finding_id": "f2", "category": "source", "summary": "wrong"}]);
    let raw = serde_json::to_string(&v).unwrap();
    let error = parse_review_verdict(raw.as_bytes(), &parsed).unwrap_err();
    assert_eq!(
        error.check.as_deref(),
        Some("verdict.identity.context_sha256")
    );
    let defect = classify_verdict_defect(raw.as_bytes(), &parsed).expect("defect");
    assert_eq!(defect.0, "verdict.identity.context_sha256");
    // A wrong context plus a bad decision is not a narrow defect.
    let mut v = verdict(&target, &sha, "revise");
    v["context_sha256"] = json!("0".repeat(64));
    v["decision"] = json!("bogus");
    v["findings"] = json!([{"finding_id": "f2", "category": "source", "summary": "wrong"}]);
    let raw = serde_json::to_string(&v).unwrap();
    assert!(classify_verdict_defect(raw.as_bytes(), &parsed).is_none());
}
