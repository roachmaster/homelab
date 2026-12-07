use super::*;

#[test]
fn binding_and_retention() {
    let task = json!({
        "id": "11111111-1111-1111-1111-111111111111",
        "revision": 3,
        "status": "cancelled",
        "latest_attempt_id": null,
    });
    let binding = task_binding(&task);
    assert_eq!(binding["revision"], json!("3"));
    assert_eq!(binding["latest_attempt_id"], Value::Null);
    assert!(is_retained_source(&task, std::slice::from_ref(&binding)));
    assert!(!is_retained_source(&task, &[]));
}

struct NoEvidence;

impl RetryEvidencePort for NoEvidence {
    fn read(
        &self,
        _owner: &str,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(Vec::new())
    }
}

#[test]
fn continuation_authorities_and_qualification() {
    let workflow_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let task = json!({
        "id": task_id.to_string(),
        "workflow_id": workflow_id.to_string(),
        "latest_attempt_id": attempt_id.to_string(),
        "revision": 2,
        "mode": "plan",
        "status": "needs_reconcile",
    });
    let unstarted = BoundUnstartedPlanAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 2,
    };
    assert!(unstarted.validate(&task, "native_startup").is_ok());
    assert!(unstarted.validate(&task, "plan_direction").is_err());
    let direction = BoundPlanDirectionAuthority {
        workflow_id,
        task_id,
        attempt_id,
        revision: 2,
        review_id: None,
    };
    let mut implement = task.clone();
    implement["mode"] = json!("implement");
    assert!(direction.validate(&implement, "plan_direction").is_ok());
    assert!(direction.validate(&task, "plan_direction").is_err());

    let service = WorkflowContinuation::new(
        Box::new(NoEvidence),
        vec![("codex-author".to_string(), "feature/codex".to_string())],
    );
    assert!(service.branch_qualified("codex-author"));
    assert!(!service.branch_qualified("agy-primary"));
    let wrong_branch = WorkflowContinuation::new(
        Box::new(NoEvidence),
        vec![("codex-author".to_string(), "feature/other".to_string())],
    );
    assert!(!wrong_branch.branch_qualified("codex-author"));

    assert!(!evidence_exhausted(&[
        json!({"status": "resolved", "used": 1, "attempt_limit": 20})
    ]));
    assert!(evidence_exhausted(&[
        json!({"status": "open", "used": 0, "attempt_limit": 20})
    ]));
    assert!(evidence_exhausted(&[
        json!({"status": "resolved", "used": 20, "attempt_limit": 20})
    ]));
}

#[test]
fn direction_dto_validation() {
    let id = Uuid::nil();
    assert!(
        ApprovedPlanDirectionResume::new("homelab", id, id, 1, id, id, &"b".repeat(40)).is_ok()
    );
    assert!(
        ApprovedPlanDirectionResume::new("homelab", id, id, 1, id, id, &"b".repeat(39)).is_err()
    );
}

#[test]
fn dto_validation() {
    let id = Uuid::nil();
    assert!(PolicyIncidentContinuation::new("homelab", id, &"a".repeat(64), id, "note").is_ok());
    assert!(
        PolicyIncidentContinuation::new("homelab", id, &"a".repeat(64), id, "bad\nnote").is_err()
    );
    assert!(UnstartedPlanResume::new("homelab", id, id, 1, id, id, &"b".repeat(40)).is_ok());
    assert!(UnstartedPlanResume::new("homelab", id, id, 0, id, id, &"b".repeat(40)).is_err());
}
