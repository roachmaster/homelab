use super::*;

#[test]
fn failure_kinds_match_the_python_frozenset() {
    let mut kinds: Vec<&str> = FAILURE_KINDS.to_vec();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), FAILURE_KINDS.len());
    assert!(FAILURE_KINDS.contains(&"feedback_delivery"));
    assert!(FAILURE_KINDS.contains(&"reviewer_correction"));
}

#[test]
fn phase_plan_shape_for_both_scopes() {
    let branch = event_phases_for_scope("feature/x");
    let main = event_phases_for_scope("main");
    assert_eq!(branch[0].phase_id, "source-preflight");
    assert_eq!(branch[0].logical_gate, "source-preflight");
    assert_eq!(main[0].logical_gate, "check");
    assert_eq!(branch.last().unwrap().phase_id, "backend-memory");
    assert_eq!(main.last().unwrap().phase_id, "backend-main");
    assert!(main
        .iter()
        .any(|phase| phase.phase_id == "browser-journeys"));
    assert!(!branch
        .iter()
        .any(|phase| phase.phase_id == "browser-journeys"));
    // 5 fixed + 4 all-features builds + 10 variant compiles + 1 ui
    // + 4 all-features gates + 18 variant test/lint + 2 tail + 1/2.
    assert_eq!(branch.len(), 45);
    assert_eq!(main.len(), 46);
}

#[test]
fn stage_evidence_binds_to_the_closed_plan() {
    let phases = event_phases_for_scope("feature/x");
    let checks: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let evidence = event_stage_evidence("feature/x", &Value::Array(checks.clone()), None).unwrap();
    assert_eq!(evidence["failure_kind"], Value::Null);
    assert!(evidence["passed_kinds"]
        .as_array()
        .unwrap()
        .contains(&json!("tests")));
    let mut short = checks.clone();
    short.pop();
    assert!(event_stage_evidence("feature/x", &Value::Array(short), None).is_err());
    let mut failing = checks;
    let last = failing.len() - 1;
    failing[last]["returncode"] = json!(2);
    // A failed phase with no failure reason is refused, exactly
    // as Python raises; with a reason the kind is the phase's.
    assert!(event_stage_evidence("feature/x", &Value::Array(failing.clone()), None).is_err());
    let evidence =
        event_stage_evidence("feature/x", &Value::Array(failing), Some("phase_failed")).unwrap();
    assert_eq!(evidence["failure_kind"], json!("tests"));
    let evidence = event_stage_evidence(
        "feature/x",
        &Value::Array(vec![]),
        Some("verification_unavailable"),
    )
    .unwrap();
    assert_eq!(evidence["failure_kind"], json!("infrastructure"));
}
