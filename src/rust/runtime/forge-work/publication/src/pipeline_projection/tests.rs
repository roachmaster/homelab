use super::*;

#[test]
fn identify_known_plans() {
    let names: Vec<String> = ["check", "real-browser", "pr-fast-gate"]
        .iter()
        .map(|name| name.to_string())
        .collect();
    let plan = identify_plan(&names).unwrap();
    assert_eq!(plan.profile, LEGACY_PROFILE);
    assert!(identify_plan(&["nope".to_string()]).is_none());
}

#[test]
fn latest_build_selection() {
    let events = vec![
        json!({"build_number": 1, "queue_id": 10, "event_kind": "build_started"}),
        json!({"build_number": 2, "queue_id": 11, "event_kind": "build_started"}),
        json!({"build_number": null, "queue_id": 11, "event_kind": "build_queued"}),
        json!({"build_number": null, "queue_id": 10, "event_kind": "build_queued"}),
    ];
    let kept = select_latest_build_events(&events);
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|row| row["queue_id"] == json!(11)));
}

#[test]
fn projection_terminal_observation_overrides() {
    let plan = identify_plan(
        &["source-preflight", "check", "in-memory-backend"]
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let events = vec![
        json!({"sequence": 1, "event_kind": "build_started", "occurred_at": 1000.0}),
        json!({"sequence": 2, "event_kind": "stage_started", "stage_name": "check"}),
    ];
    let observation = vec![
        json!({"name": "source-preflight", "status": "success"}),
        json!({"name": "check", "status": "failure"}),
        json!({"name": "in-memory-backend", "status": "skipped"}),
    ];
    let projected = project_pipeline_stages(ProjectStagesParams {
        plan: Some(plan),
        events,
        observation: Some(observation),
        now: Some(1001.0),
        ..Default::default()
    });
    assert_eq!(projected["pipeline_phase"], "complete");
    assert_eq!(projected["pipeline_availability"], "available");
    let stages = projected["pipeline_stages"].as_array().unwrap();
    assert_eq!(stages[0]["status"], "passed");
    assert_eq!(stages[1]["status"], "failed");
    assert_eq!(stages[2]["status"], "not_run");
}

#[test]
fn projection_no_run() {
    let projected = project_pipeline_stages(ProjectStagesParams::default());
    assert_eq!(projected, no_run());
}
#[test]
fn stage_only_execution_witness_preserves_clock_and_explicit_start_priority() {
    let plan = CiGateContractFactory::new(SCOPED_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let event = json!({"event_kind":"stage_started","stage_name":plan.logical_checks[0],"occurred_at":1000.0});
    let project = |events, now| {
        project_pipeline_stages(ProjectStagesParams {
            plan: Some(plan.clone()),
            events,
            now: Some(now),
            ..Default::default()
        })
    };
    assert_eq!(
        project(vec![event.clone()], 1001.0)["pipeline_phase"],
        "running"
    );
    assert_eq!(
        project(vec![event.clone()], 4000.0)["pipeline_phase"],
        "unknown"
    );
    let explicit = json!({"event_kind":"build_started","occurred_at":3999.0});
    assert_eq!(
        project(vec![event.clone(), explicit.clone()], 4000.0)["pipeline_phase"],
        "running"
    );
    assert_eq!(
        recorded_run_start(&[event.clone(), explicit], &plan.logical_checks),
        Some(json!(3999.0))
    );
    let mut unknown = event.clone();
    unknown["stage_name"] = json!("unregistered-stage");
    assert_eq!(
        project(vec![unknown.clone()], 1001.0)["pipeline_phase"],
        "unknown"
    );
    assert!(recorded_run_start(&[unknown], &plan.logical_checks).is_none());
    let mut malformed = event.clone();
    malformed["occurred_at"] = json!("not-time");
    assert_eq!(
        project(vec![malformed], 1001.0)["pipeline_phase"],
        "unknown"
    );
    let earlier = json!({"event_kind":"stage_completed","stage_name":plan.logical_checks[0],"stage_status":"success","occurred_at":999.0});
    assert_eq!(
        recorded_run_start(&[event, earlier], &plan.logical_checks),
        Some(json!(999.0))
    );
}
#[test]
fn correlation_runs_sort_by_recorded_time_not_timestamp_spelling() {
    let event = |action: &str, stamp: &str, build: i64| json!({"action_id":action,"event_kind":"build_started","branch_scope":"main","branch":"main","job_name":NATIVE_JENKINS_JOB,"build_number":build,"occurred_at":stamp,"sequence":build});
    let result = project_correlation_cicd(CorrelationParams {
        correlation_id: "fixture".into(),
        branch_state: None,
        waiting_on_branch_owner: false,
        stage_results: vec![],
        lifecycle_events: vec![
            event("later", "2026-11-28T00:00:00.001Z", 1),
            event("earlier", "2026-11-28T00:00:00Z", 2),
        ],
        hosted_observations: vec![],
        post_merge_runs: vec![],
        release_status: None,
        now: None,
    });
    assert_eq!(result["runs"][0]["action_id"], "earlier");
    assert_eq!(result["runs"][1]["action_id"], "later");
}

#[test]
fn logical_stage_status_uses_failure_and_active_work_before_incomplete_states() {
    use super::cicd_runs::aggregate_stage_status;

    let cases: &[(&[&str], &str)] = &[
        (&[], "unknown"),
        (&["", ""], "unknown"),
        (&["passed", "failed", "running"], "failed"),
        (&["passed", "skipped", "running"], "running"),
        (&["", "passed", "passed"], "passed"),
        (&["passed", "waiting"], "waiting"),
        (&["passed", "not_run"], "waiting"),
        (&["not_run", "skipped"], "not_run"),
        (&["skipped", ""], "skipped"),
        (&["unknown", "passed"], "unknown"),
    ];
    for &(statuses, expected) in cases {
        let recorded = statuses
            .iter()
            .map(|&status| status.to_string())
            .collect::<Vec<_>>();
        assert_eq!(aggregate_stage_status(&recorded), expected, "{statuses:?}");
    }
}

#[test]
fn custom_receipt_phases_keep_order_labels_and_a_completion_without_events() {
    let run = cicd_runs::build_run_from_stage_results(
        "custom",
        &[
            json!({"stage_index":"5","phase_id":"smoke-check","status":"passed"}),
            json!({"stage_index":3,"label":"Policy Audit","status":"passed","created_at":200}),
        ],
        &[],
        None,
    );
    assert_eq!(run["pipeline_scope"], "branch");
    assert_eq!(run["status"], "passed");
    assert_eq!(run["phase"], "complete");
    assert!(run["started_at"].is_null());
    assert_eq!(run["completed_at"], 200);
    let stages = run["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["stage_id"], "check_3");
    assert_eq!(stages[0]["label"], "Policy Audit");
    assert_eq!(stages[1]["stage_id"], "smoke-check");
    assert_eq!(stages[1]["label"], "smoke-check");
    assert_eq!(stages[1]["sub_phases"][0]["phase_kind"], "verification");
    assert!(!stages[1]["has_console_log"].as_bool().unwrap());
}

#[test]
fn main_receipt_projects_release_stage_only_when_release_evidence_exists() {
    let row = [json!({
        "pipeline_scope":"main","logical_stage_id":"ci-verified","status":"passed","returncode":0
    })];
    let no_release = cicd_runs::build_run_from_stage_results("main-run", &row, &[], None);
    let stages = no_release["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 3);
    assert_eq!(stages[0]["status"], "passed");
    assert_eq!(stages[1]["status"], "waiting");
    assert_eq!(stages[2]["status"], "waiting");

    for (release, status, returncode) in [
        ("activated", "passed", json!(0)),
        ("blocked", "failed", Value::Null),
        ("pending", "running", Value::Null),
        ("unknown", "waiting", Value::Null),
    ] {
        let run = cicd_runs::build_run_from_stage_results("main-run", &row, &[], Some(release));
        let stage = &run["stages"][3];
        assert_eq!(stage["stage_id"], "portal-release");
        assert_eq!(stage["status"], status, "{release}");
        assert_eq!(stage["returncode"], returncode, "{release}");
    }
}

#[test]
fn hosted_checks_can_correlate_a_queued_build_without_an_action_id() {
    let result = project_correlation_cicd(CorrelationParams {
        correlation_id: "fallback-correlation".into(),
        branch_state: None,
        waiting_on_branch_owner: true,
        stage_results: vec![],
        lifecycle_events: vec![json!({
            "sequence":1,"job_name":"feature-checks","queue_id":"17","commit_sha":"candidate-fixture",
            "branch":"feature/codex","event_kind":"build_queued","occurred_at":220
        })],
        hosted_observations: vec![
            json!({"candidate_commit":"ignored","checks":"unavailable"}),
            json!({"candidate_commit":"candidate-fixture","checks":[
                {"name":"check","status":"success"},
                {"name":"real-browser","status":"failure"},
                {"name":"pr-fast-gate","status":"skipped"}
            ]}),
        ],
        post_merge_runs: vec![],
        release_status: None,
        now: Some(240.0),
    });
    assert_eq!(result["waiting_on_branch_owner"], true);
    let runs = result["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run["run_id"], "feature-checks#17");
    assert!(run["action_id"].is_null());
    assert_eq!(run["branch_name"], "feature/codex");
    assert_eq!(run["pipeline_scope"], "branch");
    assert_eq!(run["phase"], "complete");
    assert_eq!(run["status"], "failed");
    let stages = run["stages"].as_array().unwrap();
    let real_browser = stages
        .iter()
        .find(|stage| stage["stage_id"] == "real-browser")
        .unwrap();
    assert_eq!(real_browser["status"], "failed");
    assert_eq!(real_browser["returncode"], 1);
    assert_eq!(real_browser["error_count"], 1);
}
