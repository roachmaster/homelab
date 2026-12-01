use super::*;

fn bound_task() -> Value {
    json!({
        "id": "11111111-1111-1111-1111-111111111111",
        "workflow_id": "22222222-2222-2222-2222-222222222222",
        "latest_attempt_id": "33333333-3333-3333-3333-333333333333",
        "revision": 4,
        "mode": "implement",
        "status": "needs_reconcile",
    })
}

#[test]
fn authority_binding() {
    let authority = BoundPlanLineageAuthority {
        workflow_id: Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap(),
        task_id: Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
        attempt_id: Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap(),
        revision: 4,
    };
    let task = bound_task();
    assert!(authority.validate(&task, "plan_lineage_fix").is_ok());
    assert!(authority.validate(&task, "plan_direction").is_err());
    let mut moved = task.clone();
    moved["revision"] = json!(5);
    assert!(authority.validate(&moved, "plan_lineage_fix").is_err());
    let mut queued = task.clone();
    queued["status"] = json!("queued");
    assert!(authority.validate(&queued, "plan_lineage_fix").is_err());
}

#[test]
fn evidence_gate() {
    let receipt = json!({"workspace_digest": "ws-digest"});
    let packet = json!({"workspace_digest": "src-digest"});
    let task = json!({"base_revision": "abc123"});
    let good = json!({
        "qualified_commit": "0123456789abcdef0123456789abcdef01234567",
        "workspace_digest": "ws-digest",
        "source_digest": "src-digest",
        "candidate_commit": "abc123",
        "scope_stopped": true,
    });
    assert!(evidence_valid(&good, &receipt, &packet, &task));
    let mut upper = good.clone();
    upper["qualified_commit"] = json!("0123456789ABCDEF0123456789abcdef01234567");
    assert!(!evidence_valid(&upper, &receipt, &packet, &task));
    let mut extra = good.clone();
    extra["note"] = json!("x");
    assert!(!evidence_valid(&extra, &receipt, &packet, &task));
    let mut wrong_ws = good.clone();
    wrong_ws["workspace_digest"] = json!("other");
    assert!(!evidence_valid(&wrong_ws, &receipt, &packet, &task));
    let mut unstopped = good.clone();
    unstopped["scope_stopped"] = json!(false);
    assert!(!evidence_valid(&unstopped, &receipt, &packet, &task));
}
