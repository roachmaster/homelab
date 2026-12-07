use super::super::*;
#[test]
fn failed_event_failure_cause_is_optional_typed_and_bounded() {
    let json = r#"{"event_id":"77777777-7777-4777-8777-777777777777","correlation_id":"99999999-9999-4999-8999-999999999999","sequence":5,"kind":"failed","created_at":"2026-11-26T08:00:00Z","failure":{"cause":"malformed_output","summary":"The coding agent returned malformed machine output."}}"#;
    let event: WorkLogEvent = serde_json::from_str(json).unwrap();
    let failure = event.failure.as_ref().unwrap();
    assert_eq!(failure.cause, WorkFailureCause::MalformedOutput);
    assert!(failure.is_valid());
    assert!(
        serde_json::from_str::<WorkLogEvent>(&json.replace("malformed_output", "host_logs"))
            .is_err()
    );
    let old = json.split(r#","failure""#).next().unwrap().to_string() + "}";
    assert!(serde_json::from_str::<WorkLogEvent>(&old)
        .unwrap()
        .failure
        .is_none());
    let long = WorkEventFailure {
        cause: WorkFailureCause::AgentFailed,
        summary: "x".repeat(513),
    };
    assert!(!long.is_valid());
}
#[test]
fn escalated_workflow_progress_carries_optional_typed_cause() {
    let json = r#"{"event_id":"77777777-7777-4777-8777-777777777779","correlation_id":"99999999-9999-4999-8999-999999999999","sequence":7,"kind":"checkpoint","created_at":"2026-11-26T09:00:00Z","workflow_progress":{"workflow_id":"66666666-6666-4666-8666-666666666666","phase":"escalated","summary":"The bounded main integration budget is exhausted.","escalation_cause":"budget_exhausted"}}"#;
    let event: WorkLogEvent = serde_json::from_str(json).unwrap();
    let progress = event.workflow_progress.as_ref().unwrap();
    assert_eq!(
        progress.escalation_cause,
        Some(WorkEscalationCause::BudgetExhausted)
    );
    assert!(progress.is_valid());
    assert!(serde_json::from_str::<WorkLogEvent>(
        &json.replace("budget_exhausted", "sha_mismatch")
    )
    .is_err());
    let old = json.replace(r#","escalation_cause":"budget_exhausted""#, "");
    let old: WorkLogEvent = serde_json::from_str(&old).unwrap();
    assert!(old.workflow_progress.unwrap().escalation_cause.is_none());
    let mut wrong_phase = progress.clone();
    wrong_phase.phase = WorkWorkflowPhase::Implement;
    assert!(!wrong_phase.is_valid());
}
#[test]
fn checkpoint_deadline_extension_is_optional_typed_and_bounded() {
    let json = r#"{"event_id":"77777777-7777-4777-8777-777777777778","correlation_id":"99999999-9999-4999-8999-999999999999","sequence":6,"kind":"checkpoint","created_at":"2026-11-26T08:30:00Z","deadline_extension":{"attempt_id":"88888888-8888-4888-8888-888888888888","extension_no":1,"previous_deadline":"2026-11-26T08:32:00Z","new_deadline":"2026-11-26T08:42:00Z","signal":"output"}}"#;
    let event: WorkLogEvent = serde_json::from_str(json).unwrap();
    let extension = event.deadline_extension.as_ref().unwrap();
    assert_eq!(extension.signal, WorkDeadlineSignal::Output);
    assert!(extension.is_valid());
    assert!(
        serde_json::from_str::<WorkLogEvent>(&json.replace("\"output\"", "\"heartbeat\"")).is_err()
    );
    let mut backwards = extension.clone();
    backwards.new_deadline = "2026-11-26T08:00:00Z".into();
    assert!(!backwards.is_valid());
    let mut zero = extension.clone();
    zero.extension_no = 0;
    assert!(!zero.is_valid());
}
#[test]
fn failure_reasons_are_optional_bounded_and_tied_to_their_code() {
    let wire = serde_json::json!({
        "kind": "work_failed",
        "request_id": "r",
        "code": "result_mismatch",
        "reason": "policy_stale",
    });
    let failed: WorkResponse = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        failed,
        WorkResponse::WorkFailed {
            request_id: "r".into(),
            code: WorkFailure::ResultMismatch,
            reason: Some(WorkFailureReason::PolicyStale),
        }
    );
    assert_eq!(serde_json::to_value(&failed).unwrap(), wire);
    let legacy = WorkResponse::WorkFailed {
        request_id: "r".into(),
        code: WorkFailure::ResultMismatch,
        reason: None,
    };
    assert_eq!(
        serde_json::to_value(&legacy).unwrap(),
        serde_json::json!({"kind": "work_failed", "request_id": "r", "code": "result_mismatch"})
    );
    let mut unknown = wire;
    unknown["reason"] = "other_profile_digest".into();
    assert!(serde_json::from_value::<WorkResponse>(unknown).is_err());
    for (reason, code) in [
        (WorkFailureReason::BaseStale, WorkFailure::ResultMismatch),
        (
            WorkFailureReason::PolicyMissing,
            WorkFailure::ResultMismatch,
        ),
        (
            WorkFailureReason::WorkflowProfile,
            WorkFailure::ResultMismatch,
        ),
        (WorkFailureReason::ProfileDisabled, WorkFailure::Denied),
        (WorkFailureReason::ModeNotGranted, WorkFailure::Denied),
    ] {
        assert_eq!(reason.code(), code);
    }
    // A reason refines only submit replies with its own code.
    let events = WorkRequest::WorkEvents {
        request_id: "r".into(),
        project_alias: "p".into(),
        task_id: "00000000-0000-0000-0000-000000000000".into(),
        after_sequence: 0,
        limit: 50,
    };
    assert!(legacy.valid_for(&events, 409));
    assert!(!failed.valid_for(&events, 409));
}
#[test]
fn configured_backends_have_stable_wire_names_and_labels() {
    for (backend, wire, label) in [
        (
            WorkBackend::Antigravity,
            "antigravity",
            "Gemini / Antigravity",
        ),
        (WorkBackend::Codex, "codex", "Codex"),
        (WorkBackend::Grok, "grok", "Grok"),
        (WorkBackend::Muse, "muse", "Muse Code"),
    ] {
        assert_eq!(serde_json::to_value(backend).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<WorkBackend>(wire.into()).unwrap(),
            backend
        );
        assert_eq!(backend.label(), label);
    }
    assert!(serde_json::from_str::<WorkBackend>("\"unconfigured\"").is_err());
}
#[test]
fn timestamps_and_cursors_are_canonical_and_bounded() {
    assert!(valid_work_timestamp("2024-02-29T12:00:00.100Z"));
    assert!(!valid_work_timestamp("2023-02-29T12:00:00Z"));
    assert!(!valid_work_timestamp("2026-01-01T25:00:00Z"));
    assert!(work_result_cursor(&format!("{}.16384", "a".repeat(64))).is_some());
    assert!(work_result_cursor(&format!("{}.01", "a".repeat(64))).is_none());
}
#[test]
fn queued_receipt_replay_and_independent_event_sequences() {
    let request = WorkRequest::WorkEvents {
        request_id: "r".into(),
        project_alias: "p".into(),
        task_id: "00000000-0000-0000-0000-000000000000".into(),
        after_sequence: 4,
        limit: 50,
    };
    let reply = WorkResponse::WorkEvents {
        request_id: "r".into(),
        project_alias: "p".into(),
        task_id: "00000000-0000-0000-0000-000000000000".into(),
        revision: 2,
        status: WorkStatus::Running,
        events: vec![WorkLogEvent {
            event_id: "77777777-7777-4777-8777-777777777777".into(),
            correlation_id: "99999999-9999-4999-8999-999999999999".into(),
            progress_verified: false,
            external_progress: None,
            workflow_progress: None,
            failure: None,
            deadline_extension: None,
            attribution: None,
            sequence: 5,
            kind: WorkEventKind::Checkpoint,
            progress: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        }],
        next_sequence: 5,
    };
    assert!(reply.valid_for(&request, 200));
    assert!(!reply.valid_for(&request, 202));
}
fn pipeline_review_json() -> serde_json::Value {
    serde_json::json!({
        "auto_repair": false,
        "stage": "awaiting_decision",
        "round": 1,
        "max_rounds": 3,
        "open_findings": 0,
        "verified_findings": 0,
        "required_hosted_green": false,
        "can_accept": false,
        "can_repair": true,
        "can_retry": false,
        "candidate_commit": "e7a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9",
        "pipeline_stages": [
            {"id": "check", "label": "make ci", "status": "passed"},
            {"id": "real-browser", "label": "make ui-qa", "status": "running"},
            {"id": "backend-suites", "label": "all backend suites", "status": "waiting",
             "finding_id": null, "finding_summary": null, "detail": null}
        ],
        "pipeline_availability": "partial",
        "pipeline_phase": "running"
    })
}
#[test]
fn pipeline_stages_serialize_and_parse_with_new_fields() {
    let review: WorkReviewSummary = serde_json::from_value(pipeline_review_json()).unwrap();
    assert!(review.is_valid());
    assert_eq!(review.pipeline_stages.len(), 3);
    assert_eq!(review.pipeline_stages[0].status, PipelineStageState::Passed);
    assert_eq!(review.pipeline_availability, PipelineAvailability::Partial);
    assert_eq!(review.pipeline_phase, PipelinePhase::Running);
    let round_tripped: WorkReviewSummary =
        serde_json::from_str(&serde_json::to_string(&review).unwrap()).unwrap();
    assert_eq!(round_tripped, review);
}
#[test]
fn old_review_snapshots_parse_without_pipeline_fields() {
    let mut legacy = pipeline_review_json();
    let object = legacy.as_object_mut().unwrap();
    object.remove("pipeline_stages");
    object.remove("pipeline_availability");
    object.remove("pipeline_phase");
    let review: WorkReviewSummary = serde_json::from_value(legacy).unwrap();
    assert!(review.is_valid());
    assert!(review.pipeline_stages.is_empty());
    assert_eq!(review.pipeline_availability, PipelineAvailability::NoRun);
    assert_eq!(review.pipeline_phase, PipelinePhase::Unknown);
    // Serializing an old snapshot omits the empty/defaulted fields.
    let serialized = serde_json::to_value(&review).unwrap();
    assert!(serialized.get("pipeline_stages").is_none());
}
#[test]
fn pipeline_stage_validation_bounds() {
    let mut review: WorkReviewSummary = serde_json::from_value(pipeline_review_json()).unwrap();
    assert!(review.is_valid());
    review.pipeline_stages = (0..17)
        .map(|i| PipelineStageStatus {
            id: format!("s{i:02}"),
            label: format!("Stage {i}"),
            status: PipelineStageState::Waiting,
            finding_id: None,
            finding_summary: None,
            detail: None,
        })
        .collect();
    assert!(!review.is_valid());
    review.pipeline_stages.truncate(2);
    review.pipeline_stages[1].id = review.pipeline_stages[0].id.clone();
    assert!(!review.is_valid());
    review.pipeline_stages[1].id = "bad id!".into();
    assert!(!review.is_valid());
}
