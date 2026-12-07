use super::*;
use serde_json::json;

use super::fixtures::{service, submit_body};

#[test]
fn submit_dispatches_and_projects_the_receipt() {
    let service = service();
    let command = decode(WorkDestination::Submit, "req-1", &submit_body()).expect("decode");
    let (status, body) = service
        .dispatch(WorkDestination::Submit, "req-1", command, None)
        .expect("dispatch");
    assert_eq!(status, 202);
    assert_eq!(body["event"]["kind"], "work_submitted");
    assert_eq!(body["event"]["status"], "queued");
    assert_eq!(body["event"]["recipe_digest"], "b".repeat(64));
    assert!(body["event"].get("actor").is_none());
}

#[test]
fn submit_grants_fail_before_the_store() {
    let service = service();
    let mut body = submit_body();
    body.as_object_mut()
        .unwrap()
        .insert("project_alias".to_string(), json!("other"));
    // "other" is a valid identifier but not an allowed project.
    let command = decode(WorkDestination::Submit, "req-1", &body).expect("decode");
    let error = service
        .dispatch(WorkDestination::Submit, "req-1", command, None)
        .expect_err("grant");
    let (status, failure) = failed(Some("req-1"), &error);
    assert_eq!(status, 403);
    assert_eq!(failure["event"]["code"], "denied");
    assert!(failure["event"].get("reason").is_none());
}

#[test]
fn get_merges_the_projection() {
    let service = service();
    let body = json!({
        "kind": "work_get",
        "request_id": "req-1",
        "project_alias": "homelab",
        "task_id": "00000000-0000-0000-0000-000000000007",
    });
    let command = decode(WorkDestination::Get, "req-1", &body).expect("decode");
    let (status, body) = service
        .dispatch(WorkDestination::Get, "req-1", command, None)
        .expect("dispatch");
    assert_eq!(status, 200);
    assert_eq!(body["event"]["kind"], "work_opened");
    assert_eq!(body["event"]["task"]["progress"], 3);
    assert_eq!(body["event"]["task"]["status"], "queued");
}
