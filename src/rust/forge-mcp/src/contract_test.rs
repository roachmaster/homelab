use super::*;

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
fn error_codes_are_distinct() {
    let codes = [
        McError::StaleBase {
            expected: "a".into(),
            got: "b".into(),
        }
        .code(),
        McError::StaleDigest.code(),
        McError::GrantRevoked {
            profile: "p".into(),
        }
        .code(),
        McError::NotFound { what: "w".into() }.code(),
    ];
    let mut sorted = codes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), codes.len());
}

#[test]
fn events_limit_clamped() {
    match parse_tool_call("forge.events_list", &json!({ "limit": 99999 })).unwrap() {
        McRequest::EventsList { limit } => assert_eq!(limit, 500),
        _ => panic!("wrong variant"),
    }
}
