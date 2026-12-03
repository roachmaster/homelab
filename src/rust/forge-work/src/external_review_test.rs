use super::*;
use crate::artifact_identity::{ArtifactEntry, ArtifactManifest};
use crate::external_identity::{ArtifactSourcePort, ExternalCandidateIdentityProvider};

fn uuid(n: u8) -> String {
    format!("{n:08x}-0000-0000-0000-000000000000")
}

fn plan_target() -> Value {
    let source = "the external plan";
    json!({
        "version": 1, "kind": "external_database_review",
        "workflow_id": uuid(1), "review_id": uuid(2), "reviewer_task_id": uuid(3),
        "reviewer_profile": "codex-reviewer", "target_kind": "plan",
        "source_task_id": uuid(4), "source_assignment_id": uuid(5),
        "source_sha256": sha256_hex(source.as_bytes()), "source_revision": 1,
        "source_base_revision": "a".repeat(40), "review_base_revision": "b".repeat(40),
        "request_prompt": "review", "acceptance_criteria": "",
        "source_content": source, "approved_plan": null, "candidate": null,
        "required_attestations": [],
    })
}

struct FakeArtifacts;

impl ArtifactSourcePort for FakeArtifacts {
    fn acquire(&mut self, _repository: &str, commit: &str) -> Result<ArtifactManifest, String> {
        let marker = if commit == "candidate" { "a" } else { "b" };
        ArtifactManifest::new(vec![ArtifactEntry::new(
            "src/lib.rs",
            "100644",
            4,
            &marker.repeat(64),
        )
        .unwrap()])
    }
}

fn code_target_v2() -> (String, String) {
    let mut provider = ExternalCandidateIdentityProvider {
        artifacts: FakeArtifacts,
    };
    let plan = crate::artifact_identity::CiPlan {
        profile: "forge-external-db-v2".into(),
        scope: "branch".into(),
        checks: vec![vec!["make".into(), "ci".into()]],
        required_hosted_checks: vec![],
        result_version: json!(1),
        coverage: json!(null),
        phases: vec![],
    };
    let body = crate::artifact_identity::ci_policy_body(&plan, &"c".repeat(64)).unwrap();
    let generation = uuid(9);
    let (_snapshot, reference) = provider
        .prepare("repo", "candidate", "base", &body, &generation, &|_| true)
        .unwrap();
    let source = "the code artifact";
    let plan_content = "the approved plan";
    let target = json!({
        "version": 2, "kind": "external_database_review",
        "workflow_id": uuid(1), "review_id": uuid(2), "reviewer_task_id": uuid(3),
        "reviewer_profile": "codex-reviewer", "target_kind": "code",
        "source_task_id": uuid(4), "source_assignment_id": uuid(5),
        "source_sha256": sha256_hex(source.as_bytes()), "source_revision": 2,
        "source_base_revision": "a".repeat(40), "review_base_revision": "b".repeat(40),
        "request_prompt": "review", "acceptance_criteria": "",
        "source_content": source,
        "approved_plan": {
            "assignment_id": uuid(6), "sha256": sha256_hex(plan_content.as_bytes()),
            "content": plan_content,
        },
        "candidate": {
            "candidate_commit": "b".repeat(40), "candidate_tree": "d".repeat(40),
            "integration_base": "e".repeat(40),
            "identity_protocol": "content-v2",
            "prepare_action_id": generation,
            "content_identity": reference,
        },
        "required_attestations": ["make-ci"],
    });
    let raw = serde_json::to_string(&target).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    (raw, sha)
}

#[test]
fn plan_target_and_verdict_rules() {
    let target = plan_target();
    let raw = serde_json::to_string(&target).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    let parsed = validate_target(&raw, &sha).unwrap();
    let verdict = json!({
        "version": 1, "workflow_id": uuid(1), "review_id": uuid(2),
        "reviewer_task_id": uuid(3), "source_assignment_id": uuid(5),
        "source_sha256": target["source_sha256"], "context_sha256": sha,
        "target_kind": "plan", "decision": "approve", "summary": "fine",
        "findings": [], "attested_finding_ids": [],
    });
    let raw_verdict = serde_json::to_string(&verdict).unwrap();
    assert!(parse_verdict(&raw_verdict, &parsed, &sha).is_ok());
    // A plan target carrying a candidate is refused.
    let mut bad = plan_target();
    bad["candidate"] = json!({});
    let raw = serde_json::to_string(&bad).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    assert_eq!(
        validate_target(&raw, &sha).unwrap_err(),
        "Plan target carries code authority"
    );
}

#[test]
fn v2_content_identity_target_validates() {
    let (raw, sha) = code_target_v2();
    let parsed = validate_target(&raw, &sha).unwrap();
    assert_eq!(parsed["version"], json!(2));
    // The same target relabeled legacy is refused.
    let mut legacy: Value = serde_json::from_str(&raw).unwrap();
    legacy["version"] = json!(1);
    let raw = serde_json::to_string(&legacy).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    assert_eq!(
        validate_target(&raw, &sha).unwrap_err(),
        "Legacy target cannot reinterpret content identity"
    );
}
