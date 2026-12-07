use super::*;
use crate::work_config::rejected_reason;
use crate::work_error::WorkError;
use crate::work_types::ControlOutcome;
use serde_json::{json, Value};
use uuid::Uuid;

use super::fixtures::summary;

#[test]
fn list_activity_fields_do_not_leak_into_detail_summary() {
    let mut item = summary();
    item.updated_at = Some("2026-11-28T00:00:00Z".into());
    item.workflow_enabled = Some(false);
    item.delivery = Some(json!({"state":"queued"}));
    item.retry_event = Some(json!({"remaining":2}));
    let listed = list_summary_dict(&item);
    assert!(listed["workflow_phase"].is_null());
    assert!(listed.get("workflow_phase").is_some());
    assert!(summary_dict(&item).get("workflow_phase").is_none());
    assert_eq!(
        listed["updated_at"],
        item.updated_at.as_ref().unwrap().as_str()
    );
    assert_eq!(listed["workflow_enabled"], false);
    assert_eq!(listed["delivery"], item.delivery.as_ref().unwrap().clone());
    assert_eq!(
        listed["retry_event"],
        item.retry_event.as_ref().unwrap().clone()
    );
    for key in ["updated_at", "workflow_enabled", "delivery", "retry_event"] {
        assert!(summary_dict(&item).get(key).is_none());
        assert!(list_summary_dict(&summary()).get(key).is_none());
    }
}

#[test]
fn durable_receipt_projection_preserves_original_values_and_private_audit() {
    let mut outcome = ControlOutcome {
        receipt_id: Uuid::new_v4(),
        task: summary(),
        replayed: true,
        recorded_receipt: None,
    };
    outcome.task.status = "completed".into();
    outcome.task.revision = 8;
    let receipt = json!({"project_alias":"homelab","task_id":outcome.task.task_id.to_string(),"base_revision":1,"revision":2,"status":"queued","recipe_digest":"b".repeat(64),"review_id":Uuid::new_v4().to_string(),"actor":{"kind":"operator","id":"private"},"source_proof":{"private":"retained"}});
    outcome.recorded_receipt = Some(receipt.clone());
    let projected = receipt_dict(&outcome, 1, true).unwrap();
    assert_eq!(projected["revision"], 2);
    assert_eq!(projected["status"], "queued");
    for private in ["actor", "source_proof", "review_id"] {
        assert!(projected.get(private).is_none());
    }
    let reviewed = receipt_with_extras(&outcome, 1, &["review_id"]).unwrap();
    assert_eq!(reviewed["review_id"], receipt["review_id"]);
    for key in [
        "task_id",
        "project_alias",
        "base_revision",
        "revision",
        "status",
        "recipe_digest",
    ] {
        let mut altered = receipt.clone();
        altered[key] = json!("invalid-bound-field");
        outcome.recorded_receipt = Some(altered);
        assert!(receipt_dict(&outcome, 1, true).is_err(), "{key}");
    }
}

#[test]
fn recorded_decision_keeps_original_mode_http_status_and_required_identity() {
    let task = summary();
    let id = Uuid::new_v4();
    let mut outcome = ControlOutcome {
        receipt_id: Uuid::new_v4(),
        task: task.clone(),
        replayed: true,
        recorded_receipt: Some(
            json!({"project_alias":task.project_alias,"task_id":task.task_id.to_string(),"base_revision":1,"revision":2,"status":"queued","mode":"implement","review_id":id.to_string()}),
        ),
    };
    outcome.task.status = "cancelled".into();
    outcome.task.mode = "plan".into();
    let plan = WorkPlanDecide {
        project_alias: "homelab".into(),
        task_id: task.task_id,
        expected_revision: 1,
        plan_attempt_id: Uuid::new_v4(),
        plan_sha256: "a".repeat(64),
        decision: "resume".into(),
        agent_profile: "grok-primary".into(),
        idempotency_key: "recorded".into(),
        note: String::new(),
        auto_repair: false,
    };
    let (status, response) = respond_plan("fixture", &plan, &outcome).unwrap();
    assert_eq!(status, 202);
    assert_eq!(response["event"]["mode"], "implement");
    assert_eq!(response["event"]["status"], "queued");
    outcome.recorded_receipt.as_mut().unwrap()["mode"] = json!("unknown-mode");
    assert!(respond_plan("fixture", &plan, &outcome).is_err());
    let review = WorkReviewDecide {
        project_alias: "homelab".into(),
        task_id: task.task_id,
        expected_revision: 1,
        idempotency_key: "recorded".into(),
        note: String::new(),
        review_id: id,
        decision: "approve".into(),
        agent_profile: "grok-primary".into(),
        findings: json!([]),
        verified_finding_ids: Vec::new(),
    };
    assert_eq!(
        respond_review("fixture", &review, &outcome).unwrap().1["event"]["review_id"],
        id.to_string()
    );
    outcome
        .recorded_receipt
        .as_mut()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("review_id");
    assert!(respond_review("fixture", &review, &outcome).is_err());
}

#[test]
fn failed_maps_codes_and_reasons() {
    let (status, body) = failed(
        Some("req-1"),
        &rejected_reason(409, "result_mismatch", "policy_stale"),
    );
    assert_eq!(status, 409);
    assert_eq!(body["event"]["kind"], "work_failed");
    assert_eq!(body["event"]["code"], "result_mismatch");
    assert_eq!(body["event"]["reason"], "policy_stale");

    let (status, body) = failed(
        Some("req-1"),
        &rejected_reason(403, "denied", "mode_not_granted"),
    );
    assert_eq!(status, 403);
    assert_eq!(body["event"]["code"], "denied");
    assert_eq!(body["event"]["reason"], "mode_not_granted");

    let (status, body) = failed(Some("req-1"), &WorkError::rejected(403, "denied"));
    assert_eq!(status, 403);
    assert!(body["event"].get("reason").is_none());

    let (status, body) = failed(Some("req-1"), &WorkError::not_found("task"));
    assert_eq!(status, 404);
    assert_eq!(body["event"]["code"], "not_found");

    let (status, body) = failed(None, &WorkError::rejected(400, "invalid_request"));
    assert_eq!(status, 400);
    assert_eq!(body, json!({"error": "invalid_request"}));
}

#[test]
fn existing_and_new_portals_negotiate_defects_on_success_and_failure() {
    let opened = json!({"event":{"kind":"work_opened","task":{"title":"T","task_kind":"defect","defect":{},"filed_defects":[]}}});
    assert_eq!(
        defect_metadata_response((200, opened.clone()), Some(1)).1,
        opened
    );
    assert_eq!(
        defect_metadata_response((200, opened), None).1["event"]["task"],
        json!({"title":"T"})
    );
    let listed =
        json!({"event":{"kind":"work_listed","tasks":[{"title":"T","task_kind":"feature"}]}});
    assert_eq!(
        defect_metadata_response((200, listed), None).1["event"]["tasks"],
        json!([{"title":"T"}])
    );
    for (reason, present) in [("defect.task_kind_filter", false), ("workflow.stale", true)] {
        let failed = json!({"event":{"kind":"work_failed","reason":reason}});
        assert_eq!(
            defect_metadata_response((400, failed.clone()), Some(1)).1,
            failed
        );
        assert_eq!(
            defect_metadata_response((400, failed), None).1["event"]
                .get("reason")
                .is_some(),
            present
        );
    }
}
#[test]
fn wrappers_strip_unnegotiated_projections() {
    let listed = (
        200,
        envelope(
            "work_listed",
            "req-1",
            json!({"tasks": [{"task_id": "t", "delivery": {"x": 1}}]}),
        ),
    );
    let (_, stripped) = delivery_response(listed.clone(), None);
    assert!(stripped["event"]["tasks"][0].get("delivery").is_none());
    let (_, kept) = delivery_response(listed, Some(1));
    assert!(kept["event"]["tasks"][0].get("delivery").is_some());

    let events = (
        200,
        envelope(
            "work_events",
            "req-1",
            json!({"events": [{"sequence": 1, "attribution": {"a": 1}, "payload": {"retry_event": {"r": 1}}}]}),
        ),
    );
    let (_, stripped) = retry_events_response(events.clone(), None);
    assert!(stripped["event"]["events"][0]["payload"]
        .get("retry_event")
        .is_none());
    let (_, stripped) = event_attribution_response(events, None);
    assert!(stripped["event"]["events"][0].get("attribution").is_none());
}
