//! Offline unit tests for `forge_drive_packet_notify` config validation, scoped grants,
//! subject-namespaced idempotency derivation, and runner receipt verification.

use super::{Config, Notifier};
use crate::db::auth::Principal;
use crate::db::task_submit::{SubmitRequest, SubmitResponse, SubmitTransportError};
use crate::DRIVE_PACKET_NOTIFY_DESTINATION;
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

struct FakeSubmitClient {
    captured: Mutex<Vec<SubmitRequest>>,
    replies: Mutex<VecDeque<Result<SubmitResponse, SubmitTransportError>>>,
}

impl FakeSubmitClient {
    fn new() -> Self {
        Self {
            captured: Mutex::new(Vec::new()),
            replies: Mutex::new(VecDeque::new()),
        }
    }

    fn push_accepted(&self, corr_id: &str, ev_id: &str, project: &str, kind: &str) {
        let project = project.to_string();
        let kind = kind.to_string();
        let corr_id = corr_id.to_string();
        let ev_id = ev_id.to_string();
        // Sentinel status 0 tells execute() to echo the live request_id into a valid 202 body.
        let template = json!({
            "correlation_id": corr_id,
            "sub_event_id": ev_id,
            "project_alias": project,
            "packet_kind": kind,
        });
        self.replies.lock().unwrap().push_back(Ok(SubmitResponse {
            status: 0,
            body: serde_json::to_vec(&template).unwrap(),
        }));
    }

    fn push_raw(&self, reply: Result<SubmitResponse, SubmitTransportError>) {
        self.replies.lock().unwrap().push_back(reply);
    }
}

impl IoClient for FakeSubmitClient {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;

    fn execute(&self, request: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        let req_id = request.request_id.clone();
        self.captured.lock().unwrap().push(request);
        let next = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected SubmitClient call");
        match next {
            Ok(resp) if resp.status == 0 => {
                let tpl: Value = serde_json::from_slice(&resp.body).unwrap();
                let kind = tpl["packet_kind"].as_str().unwrap();
                let envelope = json!({
                    "protocol_version": 1,
                    "event": {
                        "kind": "drive_packet_notified",
                        "request_id": req_id,
                        "correlation_id": tpl["correlation_id"],
                        "sub_event_id": tpl["sub_event_id"],
                        "project_alias": tpl["project_alias"],
                        "packet_kind": kind,
                        "current_stage": format!("drive.{kind}"),
                        "assigned_queue": "mac.drive.ingest",
                        "manifest_sha256": "d".repeat(64),
                        "status": "queued",
                        "sequence": 1,
                        "replayed": false,
                    }
                });
                Ok(SubmitResponse {
                    status: 202,
                    body: serde_json::to_vec(&envelope).unwrap(),
                })
            }
            other => other,
        }
    }
}

fn principal(subject: Option<&str>, read_scope: bool) -> Principal {
    Principal {
        token_id: "tok-1".into(),
        name: "Gemini automation".into(),
        scopes: if read_scope {
            ["read".into()].into()
        } else {
            Default::default()
        },
        subject: subject.map(str::to_owned),
    }
}

fn valid_config_json() -> Value {
    json!({
        "dispatch_url": "http://127.0.0.1:18083/forge/v1/dispatch",
        "credential_file": "/run/credentials/drive-packet.token",
        "grants": [
            {
                "subject": "static:aaaaaaaaaaaa",
                "project_alias": "homelab",
                "allowed_kinds": ["plan", "candidate_test"]
            },
            {
                "subject": "oauth:hmcpc_0123456789abcdef",
                "project_alias": "homelab",
                "allowed_kinds": ["pull_request"]
            }
        ]
    })
}

#[test]
fn config_requires_canonical_dispatch_url_and_deduplicated_grants() {
    assert!(Config::load(&valid_config_json()).is_ok());

    let mut legacy = valid_config_json();
    legacy["dispatch_url"] = json!("http://127.0.0.1:18083/v1/dispatch");
    assert!(Config::load(&legacy).is_err());

    let mut dup_kinds = valid_config_json();
    dup_kinds["grants"][0]["allowed_kinds"] = json!(["plan", "plan"]);
    assert!(Config::load(&dup_kinds).is_err());

    let mut empty_kinds = valid_config_json();
    empty_kinds["grants"][0]["allowed_kinds"] = json!([]);
    assert!(Config::load(&empty_kinds).is_err());
}

#[test]
fn notifier_enforces_subject_project_and_kind_grants_and_namespaces_idempotency_keys() {
    let cfg = Config::load(&valid_config_json()).unwrap();
    let fake = Arc::new(FakeSubmitClient::new());
    let mut notifier = Notifier::new(cfg);
    notifier.bind(fake.clone());

    let static_caller = principal(Some("static:aaaaaaaaaaaa"), true);
    let oauth_caller = principal(Some("oauth:hmcpc_0123456789abcdef"), true);
    let unmapped_caller = principal(Some("static:bbbbbbbbbbbb"), true);

    assert!(notifier.discoverable(&static_caller));
    assert!(notifier.discoverable(&oauth_caller));
    assert!(!notifier.discoverable(&unmapped_caller));

    // Unmapped principal and disallowed packet_kind fail closed with zero transport requests.
    let pr_args = json!({
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "patch_file_name": "slice-a.patch",
        "packet_sha256": "1".repeat(64),
        "base_revision": "2".repeat(40),
        "target_branch": "feat/slice-a",
        "summary": "Stage Slice A PR",
        "idempotency_key": "same-caller-key"
    });
    assert!(notifier.notify(&unmapped_caller, &pr_args).is_err());
    assert!(notifier.notify(&static_caller, &pr_args).is_err());
    assert!(fake.captured.lock().unwrap().is_empty());

    // OAuth caller with pull_request grant succeeds and receives deterministic receipt.
    fake.push_accepted(
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
        "homelab",
        "pull_request",
    );
    let receipt = notifier.notify(&oauth_caller, &pr_args).unwrap();
    assert_eq!(
        receipt["correlation_id"],
        "11111111-1111-4111-8111-111111111111"
    );
    assert_eq!(receipt["assigned_queue"], "mac.drive.ingest");
    assert_eq!(receipt["sequence"], 1);

    // Static caller with the same raw idempotency_key gets a distinct SHA-256 key.
    let plan_args = json!({
        "project_alias": "homelab",
        "packet_kind": "plan",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "packet_sha256": "3".repeat(64),
        "summary": "Stage Slice A plan",
        "idempotency_key": "same-caller-key"
    });
    fake.push_accepted(
        "33333333-3333-4333-8333-333333333333",
        "44444444-4444-4444-8444-444444444444",
        "homelab",
        "plan",
    );
    assert!(notifier.notify(&static_caller, &plan_args).is_ok());

    let captured = fake.captured.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].destination, DRIVE_PACKET_NOTIFY_DESTINATION);
    let body0: Value = serde_json::from_slice(&captured[0].body).unwrap();
    let body1: Value = serde_json::from_slice(&captured[1].body).unwrap();
    assert_ne!(body0["idempotency_key"], "same-caller-key");
    assert_ne!(body0["idempotency_key"], body1["idempotency_key"]);
    drop(captured);

    // 409 Conflict and transport Unavailable map to clear caller messages.
    fake.push_raw(Ok(SubmitResponse {
        status: 409,
        body: Vec::new(),
    }));
    let conflict = notifier.notify(&static_caller, &plan_args).unwrap_err();
    assert!(conflict.contains("conflicts"));

    fake.push_raw(Err(SubmitTransportError::Unavailable));
    let retry_msg = notifier.notify(&static_caller, &plan_args).unwrap_err();
    assert!(retry_msg.contains("Retry with the same idempotency_key"));
}
