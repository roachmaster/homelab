//! Review projections and the limits on exposed evidence.

use super::*;
#[test]
fn retained_review_respects_green_budget_and_original_findings() {
    let flags = json!({"auto_repair":true,"parent_task_id":null});
    let row = json!({"review_id":Uuid::new_v4().to_string(),"feedback_id":null,"repair_task_id":null,"attempt_id":Uuid::new_v4().to_string(),"phase":"local","status":"awaiting_review","round":1,"max_rounds":20,"candidate_commit":"a".repeat(40),"workspace_digest":"b".repeat(64),"gate_manifest_sha256":"forge-gate-v3/main","findings":[{"finding_id":"f1","category":"source","summary":"Recorded first finding"},{"finding_id":"f2","category":"source","summary":"Recorded second finding"}],"verified_finding_ids":["f1"],"owner_decision":{"verified_finding_ids":["f1"]},"verification":{"checks_passed":false,"toolchain":"fixture-rust"},"reason":""});
    let before = row.clone();
    let scope = ReviewBinding {
        project: "fixture",
        task: Uuid::new_v4(),
        status: "awaiting_review",
        attempt: None,
        retry: None,
    };
    let value = review_view(&flags, Some(&row), &scope, false).unwrap();
    assert_eq!(value["open_findings"], 1);
    assert_eq!(value["verified_findings"], 1);
    assert_eq!(value["findings"][0]["status"], "verified");
    assert_eq!(value["can_accept"], false);
    assert_eq!(value["can_repair"], true);
    assert_eq!(value["gate_manifest_sha256"], "forge-gate-v3/main");
    assert_eq!(row, before);
    assert_eq!(
        review_view(&flags, Some(&row), &scope, true).unwrap()["can_accept"],
        true
    );
    let exhausted = json!({"status":"exhausted","used":20,"limit":20});
    let exhausted_scope = ReviewBinding {
        retry: Some(&exhausted),
        ..scope
    };
    assert_eq!(
        review_view(&flags, Some(&row), &exhausted_scope, false).unwrap()["can_repair"],
        false
    );
    let mut invalid = row;
    invalid["findings"][0]["private_payload"] = json!("never expose");
    assert!(review_view(&flags, Some(&invalid), &exhausted_scope, false).is_err());
}
#[test]
fn hosted_exhaustion_and_running_task_never_offer_accept_or_retry() {
    let flags = json!({"auto_repair":false,"parent_task_id":null});
    let mut row = json!({"review_id":Uuid::new_v4().to_string(),"feedback_id":null,"repair_task_id":null,"attempt_id":Uuid::new_v4().to_string(),"phase":"hosted","status":"retry_infrastructure","round":1,"max_rounds":20,"candidate_commit":"a".repeat(40),"workspace_digest":"b".repeat(64),"gate_manifest_sha256":null,"findings":[],"verified_finding_ids":[],"owner_decision":null,"verification":{"hosted_status":"pending"},"reason":"hosted_wait_exhausted"});
    let scope = ReviewBinding {
        project: "fixture",
        task: Uuid::new_v4(),
        status: "running",
        attempt: None,
        retry: None,
    };
    let value = review_view(&flags, Some(&row), &scope, false).unwrap();
    assert_eq!(value["latest_check_status"], "failed");
    assert_eq!(value["can_accept"], false);
    assert_eq!(value["can_retry"], false);
    row["reason"] = json!("é".repeat(1025));
    assert_eq!(
        review_view(&flags, Some(&row), &scope, false).unwrap()["handoff_reason"]
            .as_str()
            .unwrap()
            .len(),
        2048
    );
}
