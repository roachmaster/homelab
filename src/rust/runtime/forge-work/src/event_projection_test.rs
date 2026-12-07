use super::*;
#[test]
fn raw_payload_never_becomes_public_and_native_progress_requires_ownership() {
    let attempt = Uuid::new_v4().to_string();
    let mut owned = BTreeSet::new();
    let payload = json!({"attempt_id":attempt,"progress_sequence":1,"stage":"plan","summary":"Bounded progress","actor":{"kind":"worker","id":"fixture"}});
    let render = |payload: &Value, owned: &BTreeSet<String>| {
        public_fields(
            EventKind::Checkpoint,
            payload,
            EventProjectionContext {
                owned_attempts: owned,
                external_binding: None,
                workflow_id: None,
                related_allowed: false,
            },
        )
    };
    assert_eq!(render(&payload, &owned), json!({}));
    owned.insert(attempt);
    assert_eq!(render(&payload, &owned)["progress_verified"], true);
    let mut bad = payload.clone();
    bad["command"] = json!("private fixture");
    assert_eq!(render(&bad, &owned), json!({}));
    for (key, value) in [
        ("progress_sequence", json!(true)),
        ("summary", json!("bad\0")),
        ("actor", json!({"kind":"agent","id":"fixture"})),
    ] {
        let mut bad = payload.clone();
        bad[key] = value;
        assert_eq!(render(&bad, &owned), json!({}));
    }
}
#[test]
fn stop_attribution_is_bounded_and_legacy_reason_is_not_invented() {
    let owned = BTreeSet::new();
    let project = |p: &Value| {
        public_fields(
            EventKind::Cancelled,
            p,
            EventProjectionContext {
                owned_attempts: &owned,
                external_binding: None,
                workflow_id: None,
                related_allowed: false,
            },
        )
    };
    assert_eq!(
        project(&json!({"summary":"do not expose raw legacy"})),
        json!({})
    );
    let payload = json!({"actor":{"kind":"operator","id":"fixture"},"cause":"operator_request","cause_detail":"Obsolete diagnostic","secret":"private"});
    assert_eq!(
        project(&payload),
        json!({"attribution":{"actor":{"kind":"operator","id":"fixture"},"cause":"operator_request","detail":"Obsolete diagnostic"}})
    );
    let mut bad = payload;
    bad["cause"] = json!("agent_failed");
    assert_eq!(
        project(&bad),
        json!({"attribution":{"actor":{"kind":"operator","id":"fixture"}}})
    );
}
#[test]
fn external_and_related_workflow_progress_require_separate_current_binding() {
    let owned = BTreeSet::new();
    let assignment = Uuid::new_v4().to_string();
    let workflow = Uuid::new_v4();
    let related = Uuid::new_v4().to_string();
    let binding = json!({"assignment_id":assignment,"generation":2});
    let external = json!({"provider":"muse-db","assignment_id":assignment,"generation":1,"summary":"External report","actor":{"kind":"agent","id":"fixture"}});
    let render = |payload: &Value, binding: Option<&Value>, workflow, related_allowed| {
        public_fields(
            EventKind::Checkpoint,
            payload,
            EventProjectionContext {
                owned_attempts: &owned,
                external_binding: binding,
                workflow_id: workflow,
                related_allowed,
            },
        )
    };
    assert!(render(&external, Some(&binding), None, false)
        .get("external_progress")
        .is_some());
    assert_eq!(render(&external, None, None, false), json!({}));
    let mut future = external;
    future["generation"] = json!(3);
    assert_eq!(render(&future, Some(&binding), None, false), json!({}));
    let flow = json!({"workflow_id":workflow.to_string(),"phase":"escalated","summary":"Recorded workflow checkpoint","related_task_id":related,"escalation_cause":"verification_failed","actor":{"kind":"coordinator","id":"fixture"}});
    assert!(render(&flow, None, Some(workflow), true)
        .get("workflow_progress")
        .is_some());
    assert_eq!(render(&flow, None, Some(workflow), false), json!({}));
    assert_eq!(render(&flow, None, Some(Uuid::new_v4()), true), json!({}));
    let mut bad = flow;
    bad["escalation_cause"] = json!("invented");
    assert_eq!(render(&bad, None, Some(workflow), true), json!({}));
}
#[test]
fn failed_and_deadline_fields_are_bounded_not_raw_payloads() {
    let attempt = Uuid::new_v4().to_string();
    let owned = BTreeSet::from([attempt.clone()]);
    let project = |kind, payload: &Value, owned: &BTreeSet<String>| {
        public_fields(
            kind,
            payload,
            EventProjectionContext {
                owned_attempts: owned,
                external_binding: None,
                workflow_id: None,
                related_allowed: false,
            },
        )
    };
    let failure =
        json!({"cause":"agent_failed","cause_summary":"Recorded failure","stderr":"private"});
    assert_eq!(
        project(EventKind::Failed, &failure, &owned)["failure"],
        json!({"cause":"agent_failed","summary":"Recorded failure"})
    );
    let mut oversized = failure;
    oversized["cause_summary"] = json!("é".repeat(257));
    assert!(project(EventKind::Failed, &oversized, &owned)
        .get("failure")
        .is_none());
    let deadline = json!({"stage":"deadline_extended","attempt_id":attempt,"extension_no":1,"previous_deadline":"2026-11-28T00:00:00Z","new_deadline":"2026-11-28T00:10:00Z","signal":"progress_report","actor":{"kind":"worker","id":"fixture"}});
    assert!(project(EventKind::Checkpoint, &deadline, &owned)
        .get("deadline_extension")
        .is_some());
    assert_eq!(
        project(EventKind::Checkpoint, &deadline, &BTreeSet::new()),
        json!({})
    );
    let mut backwards = deadline.clone();
    backwards["new_deadline"] = backwards["previous_deadline"].clone();
    assert_eq!(
        project(EventKind::Checkpoint, &backwards, &owned),
        json!({})
    );
    let mut bad = deadline;
    bad["extension_no"] = json!(true);
    assert_eq!(project(EventKind::Checkpoint, &bad, &owned), json!({}));
}
