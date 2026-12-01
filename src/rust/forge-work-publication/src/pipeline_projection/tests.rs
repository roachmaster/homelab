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
        jenkins_events: vec![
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
