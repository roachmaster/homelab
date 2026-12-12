//! Contract, registry, error taxonomy, and JSON codec unit tests.

use crate::contract::{
    parse_tool_call, response_to_json, DrivePacketKind, DrivePacketReceipt, McError, McRequest,
    McResponse, DRIVE_PACKET_NOTIFY_TOOL, TOOLS, WORK_SUBMIT_TOOL,
};
use serde_json::{json, Value};

#[test]
fn registry_entries_all_parse() {
    // Drift check: every registered tool must be parseable.
    for tool in TOOLS {
        let args = match tool.name {
            "forge.work_get" => json!({ "task_id": "t1" }),
            "forge.workflow_get" => json!({ "workflow_id": "w1" }),
            "forge.events_list" => json!({}),
            "forge.work_submit" => json!({
                "project_alias": "homelab", "base_revision": "abc",
                "agent_profile": "agy-primary", "prompt": "p",
                "acceptance_criteria": "ac", "idempotency_key": "k",
                "workflow_policy_digest": "d"
            }),
            "forge.work_cancel" => {
                json!({ "project_alias": "homelab", "task_id": "t1", "expected_revision": 3 })
            }
            "forge.decide" => json!({
                "project_alias": "homelab", "task_id": "t1", "expected_revision": 3,
                "plan_attempt_id": "a1", "plan_sha256": "s", "agent_profile": "codex-primary",
                "approve": true, "idempotency_key": "k"
            }),
            DRIVE_PACKET_NOTIFY_TOOL => json!({
                "project_alias": "homelab",
                "packet_kind": "plan",
                "drive_folder_path": "ide/homelab-slice-a",
                "packet_sha256": "a".repeat(64),
                "summary": "Review Slice A plan",
                "idempotency_key": "drive-plan-1"
            }),
            other => panic!("registry tool {other} has no test payload"),
        };
        assert!(parse_tool_call(tool.name, &args).is_ok(), "{}", tool.name);
    }
}

#[test]
fn unknown_tool_rejected_before_effect() {
    let err = parse_tool_call("forge.nope", &json!({})).unwrap_err();
    assert_eq!(err.code(), "invalid_args");
}

#[test]
fn missing_field_is_invalid_args() {
    let err = parse_tool_call("forge.work_get", &json!({})).unwrap_err();
    assert_eq!(err.code(), "invalid_args");
}

#[test]
fn dispatch_rejections_keep_their_codes_and_context() {
    let errors = [
        (
            McError::StaleBase {
                expected: "a".into(),
                got: "b".into(),
            },
            "stale_base",
            "stale base: expected a, got b",
        ),
        (
            McError::StaleDigest,
            "stale_digest",
            "stale workflow policy digest",
        ),
        (
            McError::GrantRevoked {
                profile: "agy-primary".into(),
            },
            "grant_revoked",
            "grant revoked or missing for profile agy-primary",
        ),
        (
            McError::NotFound {
                what: "task-1".into(),
            },
            "not_found",
            "not found: task-1",
        ),
        (
            McError::Unavailable {
                detail: "dispatcher offline".into(),
            },
            "unavailable",
            "unavailable: dispatcher offline",
        ),
    ];
    for (error, code, message) in errors {
        assert_eq!(error.code(), code);
        assert_eq!(error.message(), message);
        assert_eq!(error.to_string(), format!("{message} ({code})"));
    }
}

#[test]
fn events_limit_clamped() {
    match parse_tool_call("forge.events_list", &json!({ "limit": 99999 })).unwrap() {
        McRequest::EventsList { limit } => assert_eq!(limit, 500),
        _ => panic!("wrong variant"),
    }
}

#[test]
fn work_submit_preserves_admission_inputs_in_the_dispatch_request() {
    let revision = "a".repeat(40);
    let digest = "b".repeat(64);
    let args = json!({
        "project_alias": "homelab",
        "base_revision": revision,
        "agent_profile": "agy-primary",
        "prompt": "Exercise cancellation",
        "acceptance_criteria": "Assert cleanup",
        "idempotency_key": "request-retry",
        "workflow_policy_digest": digest
    });
    let McRequest::WorkSubmit(submit) = parse_tool_call(WORK_SUBMIT_TOOL, &args).unwrap() else {
        panic!("expected a typed submission");
    };
    assert_eq!(
        submit.dispatch_body("rpc-42"),
        json!({
            "kind": "work_submit",
            "request_id": "rpc-42",
            "mode": "plan",
            "project_alias": "homelab",
            "base_revision": revision,
            "agent_profile": "agy-primary",
            "prompt": "Exercise cancellation",
            "acceptance_criteria": "Assert cleanup",
            "idempotency_key": "request-retry",
            "workflow_policy_digest": digest
        })
    );

    let mut rejected = args;
    rejected["mode"] = json!("merge");
    let error = parse_tool_call(WORK_SUBMIT_TOOL, &rejected).unwrap_err();
    assert_eq!(error.code(), "invalid_args");
    assert!(error.message().contains("unknown field `mode`"));
}

#[test]
fn drive_packet_notify_validates_paths_branches_and_projects_dispatch_body() {
    let args = json!({
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "patch_file_name": "slice-a.patch",
        "bundle_file_name": "slice-a-bundle.zip",
        "packet_sha256": "f".repeat(64),
        "base_revision": "e".repeat(40),
        "target_branch": "feat/drive-packet-slice-a",
        "summary": "Stage Slice A PR packet",
        "idempotency_key": "drive-pr-1"
    });
    let McRequest::DrivePacketNotify(notify) =
        parse_tool_call(DRIVE_PACKET_NOTIFY_TOOL, &args).unwrap()
    else {
        panic!("expected DrivePacketNotify");
    };
    assert_eq!(notify.packet_kind, DrivePacketKind::PullRequest);
    let projected = notify.dispatch_body("req-99");
    assert_eq!(projected["kind"], "drive_packet_notify");
    assert_eq!(projected["request_id"], "req-99");
    assert_eq!(projected["packet_kind"], "pull_request");

    let mut bad_traversal = args.clone();
    bad_traversal["drive_folder_path"] = json!("ide/../secret");
    assert_eq!(
        parse_tool_call(DRIVE_PACKET_NOTIFY_TOOL, &bad_traversal)
            .unwrap_err()
            .code(),
        "invalid_args"
    );

    let mut missing_branch = args;
    missing_branch
        .as_object_mut()
        .unwrap()
        .remove("target_branch");
    assert_eq!(
        parse_tool_call(DRIVE_PACKET_NOTIFY_TOOL, &missing_branch)
            .unwrap_err()
            .code(),
        "invalid_args"
    );

    let receipt = DrivePacketReceipt {
        correlation_id: "00000000-0000-0000-0000-000000000001".into(),
        sub_event_id: "00000000-0000-0000-0000-000000000002".into(),
        project_alias: "homelab".into(),
        packet_kind: "pull_request".into(),
        current_stage: "drive.pull_request".into(),
        assigned_queue: "mac.drive.ingest".into(),
        manifest_sha256: "c".repeat(64),
        status: "queued".into(),
        sequence: 1,
    };
    assert_eq!(
        response_to_json(&McResponse::DrivePacketNotified(receipt))["drive_packet"]["sequence"],
        1
    );
}

#[test]
fn cancellation_requires_an_unsigned_revision_and_returns_its_receipt() {
    let mut args = json!({"project_alias": "homelab", "task_id": "task-1"});
    for invalid in [Value::Null, json!(-1), json!("3")] {
        args["expected_revision"] = invalid;
        assert_eq!(
            parse_tool_call("forge.work_cancel", &args).unwrap_err(),
            McError::InvalidArgs {
                detail: "missing integer field 'expected_revision'".into()
            }
        );
    }
    args["expected_revision"] = json!(3);
    assert_eq!(
        parse_tool_call("forge.work_cancel", &args).unwrap(),
        McRequest::WorkCancel {
            project_alias: "homelab".into(),
            task_id: "task-1".into(),
            expected_revision: 3
        }
    );
    assert_eq!(
        response_to_json(&McResponse::Cancelled {
            task_id: "task-1".into()
        }),
        json!({"cancelled": {"task_id": "task-1"}})
    );
}
