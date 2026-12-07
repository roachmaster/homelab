use super::*;

fn good_defect() -> Value {
    json!({
        "summary": "Claim returns the wrong task",
        "location": {
            "repo_path": "src/rust/runtime/forge-postgres/src/worker.rs",
            "function": "WorkerApi::claim",
            "commit": "0123456789abcdef0123456789abcdef01234567",
        },
        "observed_behavior": "The claim payload names a cancelled task.",
        "expected_behavior": "The claim payload names the queued head task.",
        "severity": "high",
        "evidence": "coding_events sequence 4 for the attempt",
    })
}

fn reason(error: &WorkError) -> &str {
    match error {
        WorkError::Rejected { code, .. } => code,
        _ => "",
    }
}

#[test]
fn feature_and_kind_gates() {
    assert_eq!(validate_defect("feature", None).unwrap(), None);
    assert_eq!(
        reason(&validate_defect("feature", Some(&good_defect())).unwrap_err()),
        "invalid_request:defect.unexpected_payload"
    );
    assert_eq!(
        reason(&validate_defect("bug", None).unwrap_err()),
        "invalid_request:defect.task_kind"
    );
    assert_eq!(
        reason(&validate_defect("defect", None).unwrap_err()),
        "invalid_request:defect.fields"
    );
}

#[test]
fn defect_field_gates() {
    let good = validate_defect("defect", Some(&good_defect()))
        .unwrap()
        .unwrap();
    assert_eq!(good["severity"], json!("high"));
    let mut missing = good_defect();
    missing.as_object_mut().unwrap().remove("evidence");
    assert_eq!(
        reason(&validate_defect("defect", Some(&missing)).unwrap_err()),
        "invalid_request:defect.evidence"
    );
    let mut extra = good_defect();
    extra["note"] = json!("x");
    assert_eq!(
        reason(&validate_defect("defect", Some(&extra)).unwrap_err()),
        "invalid_request:defect.fields"
    );
    let mut bad_path = good_defect();
    bad_path["location"]["repo_path"] = json!("../escape.rs");
    assert_eq!(
        reason(&validate_defect("defect", Some(&bad_path)).unwrap_err()),
        "invalid_request:defect.location.repo_path"
    );
    let mut bad_commit = good_defect();
    bad_commit["location"]["commit"] = json!("ABCDEF6789abcdef0123456789abcdef01234567");
    assert_eq!(
        reason(&validate_defect("defect", Some(&bad_commit)).unwrap_err()),
        "invalid_request:defect.location.commit"
    );
    let mut bad_severity = good_defect();
    bad_severity["severity"] = json!("urgent");
    assert_eq!(
        reason(&validate_defect("defect", Some(&bad_severity)).unwrap_err()),
        "invalid_request:defect.severity"
    );
    let mut bad_discoverer = good_defect();
    bad_discoverer["discovering_task_id"] = json!("not-a-uuid");
    assert_eq!(
        reason(&validate_defect("defect", Some(&bad_discoverer)).unwrap_err()),
        "invalid_request:defect.discovering_task_id"
    );
    let mut good_discoverer = good_defect();
    good_discoverer["discovering_task_id"] = json!("11111111-1111-1111-1111-111111111111");
    assert!(validate_defect("defect", Some(&good_discoverer)).is_ok());
}

#[test]
fn context_round_trip() {
    let feature = json!({"task_kind": "feature"});
    assert_eq!(defect_context(&feature), json!({}));
    let task = json!({"task_kind": "defect", "defect": good_defect()});
    let context = defect_context(&task);
    assert_eq!(context["triage_instructions"], json!(TRIAGE));
    assert!(validate_defect_context(&context).is_ok());
    assert!(validate_defect_context(&json!({"version": 1})).is_ok());
    let mut partial = context.clone();
    partial.as_object_mut().unwrap().remove("defect");
    assert!(validate_defect_context(&partial).is_err());
}
