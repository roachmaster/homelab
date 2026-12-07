//! Unit tests for task submission receipts and pre-transport admission checks.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::super::submitter::{Receipt, MAX_DISPATCH_BYTES};
use super::super::{Config, Submitter};
use crate::auth::Principal;

#[test]
fn submission_receipt_rejects_missing_digest_and_duplicate_fields() {
    let event = json!({
        "task_id":"00000000-0000-0000-0000-000000000001",
        "kind":"work_submitted","request_id":"r1","project_alias":"homelab",
        "revision":1,"status":"queued"
    });
    let body = json!({"protocol_version":1,"event":event}).to_string();
    assert!(serde_json::from_str::<Receipt>(&body).is_err());
    let mut event = event;
    event["recipe_digest"] = json!("a".repeat(64));
    let duplicate =
        format!("{{\"protocol_version\":1,\"protocol_version\":1,\"event\":{event}}}");
    assert!(serde_json::from_str::<Receipt>(&duplicate).is_err());
}

const GRANTED_SUBJECT: &str = "static:0123456789ab";
const ROLE_SCOPE: &str = "task submission is not granted";
const PROJECT_PROFILE: &str =
    "task submission is not granted on this project and agent profile";
const BLANK_KEY: &str = "idempotency_key must contain 1–128 bytes";
const OVERSIZED: &str = "work submission exceeds the runner request size";
const MISSING_CREDENTIAL: &str = "task submission credential is unavailable";
const TRANSPORT: &str = "runner receipt unavailable. Retry with the same idempotency key";

fn load_config() -> Config {
    Config::load(&json!({
        "dispatch_url": "http://127.0.0.1:9/v1/dispatch",
        "credential_file": "/no/such/forge-mcp-db-task-submit-credential",
        "grants": [{
            "subject": GRANTED_SUBJECT,
            "project_alias": "homelab",
            "agent_profile": "planner"
        }]
    }))
    .expect("dummy task_submit config")
}

fn caller(read: bool, subject: Option<&str>) -> Principal {
    Principal {
        token_id: "0123456789ab".into(),
        name: "dummy".into(),
        scopes: if read {
            BTreeSet::from(["read".to_string()])
        } else {
            BTreeSet::new()
        },
        subject: subject.map(str::to_string),
    }
}

fn work(project: &str, profile: &str, key: &str, prompt: &str) -> Value {
    json!({
        "project_alias": project,
        "base_revision": "0123456789abcdef0123456789abcdef01234567",
        "agent_profile": profile,
        "prompt": prompt,
        "acceptance_criteria": "dummy acceptance",
        "idempotency_key": key,
        "workflow_policy_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    })
}

fn assert_pre_transport(principal: &Principal, args: &Value, class: &str) {
    let error = Submitter::new(load_config())
        .submit(principal, args)
        .expect_err("rejection before transport");
    assert_eq!(error, class);
    assert_ne!(error, TRANSPORT);
    assert!(!error.to_ascii_lowercase().contains("postgres"));
}

#[test]
fn submit_rejects_role_or_scope_before_transport() {
    let args = work("homelab", "planner", "dummy-key", "plan the change");
    assert_pre_transport(&caller(false, Some(GRANTED_SUBJECT)), &args, ROLE_SCOPE);
    assert_pre_transport(
        &caller(true, Some("static:ffffffffffff")),
        &args,
        ROLE_SCOPE,
    );
    assert_pre_transport(&caller(true, None), &args, ROLE_SCOPE);
}

#[test]
fn submit_rejects_project_or_profile_before_transport() {
    let principal = caller(true, Some(GRANTED_SUBJECT));
    assert_pre_transport(
        &principal,
        &work("other", "planner", "dummy-key", "plan the change"),
        PROJECT_PROFILE,
    );
    assert_pre_transport(
        &principal,
        &work("homelab", "other", "dummy-key", "plan the change"),
        PROJECT_PROFILE,
    );
}

#[test]
fn submit_rejects_blank_key_before_transport() {
    assert_pre_transport(
        &caller(true, Some(GRANTED_SUBJECT)),
        &work("homelab", "planner", "   ", "plan the change"),
        BLANK_KEY,
    );
}

#[test]
fn submit_rejects_oversized_payload_before_transport() {
    assert_pre_transport(
        &caller(true, Some(GRANTED_SUBJECT)),
        &work(
            "homelab",
            "planner",
            "dummy-key",
            &"p".repeat(MAX_DISPATCH_BYTES),
        ),
        OVERSIZED,
    );
}

#[test]
fn submit_rejects_missing_credential_before_transport() {
    assert_pre_transport(
        &caller(true, Some(GRANTED_SUBJECT)),
        &work("homelab", "planner", "dummy-key", "plan the change"),
        MISSING_CREDENTIAL,
    );
}
