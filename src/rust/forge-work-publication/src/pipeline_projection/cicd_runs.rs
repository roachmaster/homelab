use serde_json::{json, Value};
use std::collections::HashMap;

use crate::ci_contract::{CiGateContractFactory, SCOPED_PROFILE};
use crate::cicd_artifacts::{BRANCH_LOGICAL_STAGES, MAIN_LOGICAL_STAGES};

use super::*;

// ---------------------------------------------------------------------------
// Correlation projection

pub(super) fn aggregate_stage_status(statuses: &[String]) -> &'static str {
    let ordered: Vec<&str> = statuses
        .iter()
        .map(|status| status.as_str())
        .filter(|status| !status.is_empty())
        .collect();
    if ordered.is_empty() {
        return "unknown";
    }
    if ordered.contains(&"failed") {
        return "failed";
    }
    if ordered.contains(&"running") {
        return "running";
    }
    if ordered.iter().all(|status| *status == "passed") {
        return "passed";
    }
    if ordered.contains(&"waiting") {
        return "waiting";
    }
    if ordered
        .iter()
        .all(|status| matches!(*status, "not_run" | "skipped"))
    {
        return if ordered.contains(&"not_run") {
            "not_run"
        } else {
            "skipped"
        };
    }
    if ordered.contains(&"passed")
        && ordered
            .iter()
            .any(|status| matches!(*status, "waiting" | "not_run"))
    {
        return "waiting";
    }
    "unknown"
}

pub(super) fn logical_stage_catalog(pipeline_scope: &str) -> Vec<(&'static str, &'static str)> {
    if pipeline_scope == "main" {
        MAIN_LOGICAL_STAGES.to_vec()
    } else {
        BRANCH_LOGICAL_STAGES.to_vec()
    }
}

pub(super) fn py_int(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(default),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        Some(Value::Bool(flag)) => i64::from(*flag),
        _ => default,
    }
}

pub(super) fn or_text(row: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if truthy(row.get(*key)) {
            return text_of(row.get(*key));
        }
    }
    None
}

pub(super) fn empty_stage(stage_id: &str, label: &str, status: &str) -> Value {
    json!({
        "stage_id": stage_id,
        "label": label,
        "status": status,
        "returncode": if status == "passed" { json!(0) } else { Value::Null },
        "duration_ms": null,
        "tests_passed": null,
        "tests_failed": null,
        "tests_skipped": null,
        "error_count": if status == "failed" { 1 } else { 0 },
        "error_excerpt": null,
        "test_framework": null,
        "test_cases": [],
        "has_console_log": false,
        "log_byte_count": 0,
        "sub_phases": [],
    })
}

pub(super) fn build_run_from_stage_results(
    action_id: &str,
    rows: &[Value],
    events_for_run: &[Value],
    release_status: Option<&str>,
) -> Value {
    let mut rows: Vec<Value> = rows.to_vec();
    rows.sort_by_key(|row| py_int(row.get("stage_index"), 0));
    let first = rows[0].clone();
    let pipeline_scope = if first.get("pipeline_scope") == Some(&json!("main")) {
        "main"
    } else {
        "branch"
    };
    let catalog = logical_stage_catalog(pipeline_scope);
    let catalog_labels: HashMap<&str, &str> = catalog.iter().copied().collect();
    // Group rows by logical stage id, preserving first-appearance
    // order.
    let mut grouped: Vec<(String, Vec<Value>)> = Vec::new();
    for row in &rows {
        let lid = or_text(row, &["logical_stage_id", "phase_id"])
            .unwrap_or_else(|| format!("check_{}", py_int(row.get("stage_index"), 0)));
        if let Some((_, members)) = grouped.iter_mut().find(|(id, _)| *id == lid) {
            members.push(row.clone());
        } else {
            grouped.push((lid, vec![row.clone()]));
        }
    }
    let uses_catalog = grouped
        .iter()
        .any(|(lid, _)| catalog_labels.contains_key(lid.as_str()));
    let mut ordered_ids: Vec<String> = Vec::new();
    if uses_catalog {
        for (sid, _label) in &catalog {
            if *sid == "portal-release"
                && !grouped.iter().any(|(lid, _)| lid == "portal-release")
                && release_status.is_none()
            {
                continue;
            }
            ordered_ids.push(sid.to_string());
        }
        for (lid, _) in &grouped {
            if !ordered_ids.contains(lid) {
                ordered_ids.push(lid.clone());
            }
        }
    } else {
        ordered_ids = grouped.iter().map(|(lid, _)| lid.clone()).collect();
    }

    let mut stages: Vec<Value> = Vec::new();
    for sid in ordered_ids.iter().take(MAX_CORRELATION_STAGES) {
        let members: &[Value] = grouped
            .iter()
            .find(|(lid, _)| lid == sid)
            .map(|(_, members)| members.as_slice())
            .unwrap_or(&[]);
        if sid == "portal-release" && members.is_empty() {
            let status = match release_status {
                Some("activated" | "deployed" | "passed" | "completed") => "passed",
                Some("failed" | "blocked") => "failed",
                Some("running" | "activating" | "building" | "deploying" | "pending") => "running",
                _ => "waiting",
            };
            let mut stage = empty_stage(
                sid,
                catalog_labels.get(sid.as_str()).unwrap_or(&sid.as_str()),
                status,
            );
            stage["returncode"] = if status == "passed" {
                json!(0)
            } else {
                Value::Null
            };
            stages.push(stage);
            continue;
        }
        if members.is_empty() {
            let prior_failed = stages
                .iter()
                .any(|stage| stage["status"] == json!("failed"));
            stages.push(empty_stage(
                sid,
                catalog_labels.get(sid.as_str()).unwrap_or(&sid.as_str()),
                if prior_failed { "not_run" } else { "waiting" },
            ));
            continue;
        }
        let statuses: Vec<String> = members
            .iter()
            .map(|member| text_of(member.get("status")).unwrap_or_else(|| "unknown".to_string()))
            .collect();
        let agg_status = aggregate_stage_status(&statuses);
        let rcs: Vec<i64> = members
            .iter()
            .filter_map(|member| {
                if is_int(member.get("returncode")) {
                    int_of(member.get("returncode"))
                } else {
                    None
                }
            })
            .collect();
        let nonzero_rc = rcs.iter().find(|rc| **rc != 0).copied();
        let rc_val: Option<i64> = nonzero_rc.or(if !rcs.is_empty() && agg_status == "passed" {
            Some(0)
        } else {
            None
        });
        let durations: Vec<i64> = members
            .iter()
            .filter_map(|member| {
                if is_int(member.get("duration_ms")) {
                    int_of(member.get("duration_ms"))
                } else {
                    None
                }
            })
            .collect();
        let duration_total: Option<i64> = if durations.is_empty() {
            None
        } else {
            Some(durations.iter().sum())
        };
        let sum_field = |key: &str| -> Option<i64> {
            let values: Vec<i64> = members
                .iter()
                .filter_map(|member| {
                    if is_int(member.get(key)) {
                        int_of(member.get(key))
                    } else {
                        None
                    }
                })
                .collect();
            if values.is_empty() {
                None
            } else {
                Some(values.iter().sum())
            }
        };
        let error_excerpt = members
            .iter()
            .find_map(|member| match member.get("error_excerpt") {
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                _ => None,
            });
        let error_count = members
            .iter()
            .filter(|member| member.get("status") == Some(&json!("failed")))
            .count();
        let mut test_framework: Option<String> = None;
        let mut test_cases: Vec<Value> = Vec::new();
        for member in members {
            if let Some(summary) = member.get("test_summary").filter(|value| value.is_object()) {
                if test_framework.is_none() {
                    if let Some(framework) =
                        summary.get("framework").and_then(|value| value.as_str())
                    {
                        test_framework = Some(framework.to_string());
                    }
                }
                if let Some(cases) = summary.get("cases").and_then(|value| value.as_array()) {
                    for case in cases {
                        if test_cases.len() >= MAX_STAGE_TEST_CASES {
                            break;
                        }
                        if let Some(name) = case.get("name").and_then(|value| value.as_str()) {
                            test_cases.push(json!({
                                "name": crate::cicd_artifacts::truncate_chars(name, 160),
                                "status": text_of(case.get("status")).unwrap_or_else(|| "unknown".to_string()),
                            }));
                        }
                    }
                }
            }
        }
        let total_log_bytes: i64 = members
            .iter()
            .map(|member| {
                if truthy(member.get("log_byte_count")) {
                    py_int(member.get("log_byte_count"), 0)
                } else {
                    0
                }
            })
            .sum();
        let sub_phases: Vec<Value> = members
            .iter()
            .take(MAX_SUB_PHASES)
            .map(|member| {
                json!({
                    "phase_id": crate::cicd_artifacts::truncate_chars(
                        &or_text(member, &["phase_id", "logical_stage_id"]).unwrap_or_else(|| "stage".to_string()), 64),
                    "phase_kind": crate::cicd_artifacts::truncate_chars(
                        &text_of(member.get("phase_kind")).unwrap_or_else(|| "verification".to_string()), 32),
                    "label": crate::cicd_artifacts::truncate_chars(
                        &or_text(member, &["label", "phase_id"]).unwrap_or_else(|| "stage".to_string()), 128),
                    "status": text_of(member.get("status")).unwrap_or_else(|| "unknown".to_string()),
                    "returncode": if is_int(member.get("returncode")) { member.get("returncode").cloned().unwrap_or(Value::Null) } else { Value::Null },
                    "duration_ms": if is_int(member.get("duration_ms")) { member.get("duration_ms").cloned().unwrap_or(Value::Null) } else { Value::Null },
                    "tests_passed": if is_int(member.get("tests_passed")) { member.get("tests_passed").cloned().unwrap_or(Value::Null) } else { Value::Null },
                    "tests_failed": if is_int(member.get("tests_failed")) { member.get("tests_failed").cloned().unwrap_or(Value::Null) } else { Value::Null },
                    "tests_skipped": if is_int(member.get("tests_skipped")) { member.get("tests_skipped").cloned().unwrap_or(Value::Null) } else { Value::Null },
                })
            })
            .collect();
        stages.push(json!({
            "stage_id": sid,
            "label": catalog_labels
                .get(sid.as_str())
                .map(|label| label.to_string())
                .unwrap_or_else(|| {
                    or_text(&members[0], &["label"]).unwrap_or_else(|| sid.clone())
                }),
            "status": agg_status,
            "returncode": rc_val,
            "duration_ms": duration_total,
            "tests_passed": sum_field("tests_passed"),
            "tests_failed": sum_field("tests_failed"),
            "tests_skipped": sum_field("tests_skipped"),
            "error_count": error_count,
            "error_excerpt": error_excerpt,
            "test_framework": test_framework,
            "test_cases": test_cases,
            "has_console_log": total_log_bytes > 0,
            "log_byte_count": total_log_bytes,
            "sub_phases": sub_phases,
        }));
    }

    let names = CiGateContractFactory::new(SCOPED_PROFILE)
        .ok()
        .and_then(|factory| {
            factory
                .create()
                .plan(if pipeline_scope == "main" {
                    "main"
                } else {
                    "detached"
                })
                .ok()
        })
        .map(|plan| plan.logical_checks)
        .unwrap_or_default();
    let started_at = recorded_run_start(events_for_run, &names);
    let completed_at = events_for_run
        .iter()
        .rev()
        .find(|event| event.get("event_kind") == Some(&json!("build_completed")))
        .and_then(|event| event.get("occurred_at").cloned())
        .or_else(|| first.get("created_at").cloned());
    let stage_statuses: Vec<String> = stages
        .iter()
        .map(|stage| stage["status"].as_str().unwrap_or_default().to_string())
        .collect();
    let overall = aggregate_stage_status(&stage_statuses);
    let phase = if matches!(overall, "passed" | "failed") {
        "complete"
    } else if overall == "running" {
        "running"
    } else {
        "unknown"
    };
    json!({
        "run_id": action_id,
        "action_id": action_id,
        "job_name": or_text(&first, &["job_name"]).unwrap_or_else(|| NATIVE_JENKINS_JOB.to_string()),
        "build_number": first.get("build_number").cloned().unwrap_or(Value::Null),
        "pipeline_scope": pipeline_scope,
        "commit_sha": first.get("commit_sha").cloned().unwrap_or(Value::Null),
        "branch_name": first.get("branch_name").cloned().unwrap_or(Value::Null),
        "branch_scope": first.get("branch_scope").cloned().unwrap_or(Value::Null),
        "phase": phase,
        "availability": "available",
        "status": overall,
        "started_at": started_at.unwrap_or(Value::Null),
        "completed_at": completed_at.unwrap_or(Value::Null),
        "stages": stages,
    })
}

pub(super) fn build_run_from_events_only(
    run_key: &str,
    events_for_run: &[Value],
    observation: Option<Vec<Value>>,
    pipeline_scope: Option<String>,
    now: Option<f64>,
) -> Value {
    let mut ordered: Vec<Value> = events_for_run.to_vec();
    ordered.sort_by_key(sequence_of);
    let first = ordered[0].clone();
    let branch_scope = ordered.iter().find_map(|event| {
        if truthy(event.get("branch_scope")) {
            text_of(event.get("branch_scope"))
        } else {
            None
        }
    });
    let pipeline_scope = pipeline_scope.unwrap_or_else(|| {
        if branch_scope.as_deref() == Some("main")
            || first.get("branch") == Some(&json!("main"))
            || text_of(first.get("job_name"))
                .unwrap_or_default()
                .contains("main")
        {
            "main".to_string()
        } else {
            "branch".to_string()
        }
    });
    let plan = observation
        .as_ref()
        .and_then(|checks| {
            let names: Vec<String> = checks
                .iter()
                .filter_map(|check| text_of(check.get("name")))
                .collect();
            identify_plan(&names)
        })
        .or_else(|| {
            CiGateContractFactory::new(SCOPED_PROFILE)
                .ok()?
                .create()
                .plan(if pipeline_scope == "main" {
                    "main"
                } else {
                    "detached"
                })
                .ok()
        })
        .expect("scoped plan always builds");
    let logical_names = plan.logical_checks.clone();
    let projected = project_pipeline_stages(ProjectStagesParams {
        plan: Some(plan),
        events: ordered.clone(),
        observation,
        now,
        ..Default::default()
    });
    let stages: Vec<Value> = projected["pipeline_stages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .take(MAX_CORRELATION_STAGES)
        .map(|stage| {
            let status = stage["status"].as_str().unwrap_or("unknown");
            json!({
                "stage_id": stage["id"],
                "label": stage["label"],
                "status": status,
                "returncode": if status == "passed" { json!(0) } else if status == "failed" { json!(1) } else { Value::Null },
                "duration_ms": null,
                "tests_passed": null,
                "tests_failed": null,
                "tests_skipped": null,
                "error_count": if status == "failed" { 1 } else { 0 },
                "error_excerpt": if truthy(stage.get("finding_summary")) { stage.get("finding_summary").cloned().unwrap_or(Value::Null) } else { stage.get("detail").cloned().unwrap_or(Value::Null) },
                "test_framework": null,
                "test_cases": [],
                "has_console_log": false,
                "log_byte_count": 0,
                "sub_phases": [],
            })
        })
        .collect();
    let started_at = recorded_run_start(&ordered, &logical_names);
    let completed_at = ordered
        .iter()
        .rev()
        .find(|event| event.get("event_kind") == Some(&json!("build_completed")))
        .and_then(|event| event.get("occurred_at").cloned());
    let build_number = ordered.iter().rev().find_map(|event| {
        if is_int(event.get("build_number")) {
            event.get("build_number").cloned()
        } else {
            None
        }
    });
    let action_id = ordered.iter().find_map(|event| {
        if truthy(event.get("action_id")) {
            text_of(event.get("action_id"))
        } else {
            None
        }
    });
    let commit_sha = ordered.iter().find_map(|event| {
        if truthy(event.get("commit_sha")) {
            event.get("commit_sha").cloned()
        } else {
            None
        }
    });
    let branch_name = ordered.iter().find_map(|event| {
        if truthy(event.get("branch")) {
            event.get("branch").cloned()
        } else {
            None
        }
    });
    let stage_statuses: Vec<String> = stages
        .iter()
        .map(|stage| stage["status"].as_str().unwrap_or_default().to_string())
        .collect();
    let overall = aggregate_stage_status(&stage_statuses);
    json!({
        "run_id": action_id.clone().unwrap_or_else(|| run_key.to_string()),
        "action_id": action_id,
        "job_name": or_text(&first, &["job_name"]).unwrap_or_else(|| NATIVE_JENKINS_JOB.to_string()),
        "build_number": build_number.unwrap_or(Value::Null),
        "pipeline_scope": pipeline_scope,
        "commit_sha": commit_sha.unwrap_or(Value::Null),
        "branch_name": branch_name.unwrap_or(Value::Null),
        "branch_scope": branch_scope,
        "phase": projected["pipeline_phase"],
        "availability": projected["pipeline_availability"],
        "status": overall,
        "started_at": started_at.unwrap_or(Value::Null),
        "completed_at": completed_at.unwrap_or(Value::Null),
        "stages": stages,
    })
}

pub struct CorrelationParams {
    pub correlation_id: String,
    pub branch_state: Option<Value>,
    pub waiting_on_branch_owner: bool,
    pub stage_results: Vec<Value>,
    pub jenkins_events: Vec<Value>,
    pub hosted_observations: Vec<Value>,
    pub post_merge_runs: Vec<Value>,
    pub release_status: Option<String>,
    pub now: Option<f64>,
}

/// Build the bounded correlation-scoped CI/CD projection across
/// branch and main runs.
pub fn project_correlation_cicd(params: CorrelationParams) -> Value {
    let mut events_list = params.jenkins_events.clone();
    events_list.sort_by_key(sequence_of);
    let mut events_by_action: Vec<(String, Vec<Value>)> = Vec::new();
    let mut events_by_build: Vec<((String, i64), Vec<Value>)> = Vec::new();
    for event in &events_list {
        if truthy(event.get("action_id")) {
            let aid = text_of(event.get("action_id")).unwrap_or_default();
            if let Some((_, rows)) = events_by_action.iter_mut().find(|(id, _)| *id == aid) {
                rows.push(event.clone());
            } else {
                events_by_action.push((aid, vec![event.clone()]));
            }
        } else {
            let job =
                or_text(event, &["job_name"]).unwrap_or_else(|| NATIVE_JENKINS_JOB.to_string());
            let number = if truthy(event.get("build_number")) {
                py_int(event.get("build_number"), 0)
            } else if truthy(event.get("queue_id")) {
                py_int(event.get("queue_id"), 0)
            } else {
                0
            };
            let key = (job, number);
            if let Some((_, rows)) = events_by_build.iter_mut().find(|(id, _)| *id == key) {
                rows.push(event.clone());
            } else {
                events_by_build.push((key, vec![event.clone()]));
            }
        }
    }

    let mut results_by_action: Vec<(String, Vec<Value>)> = Vec::new();
    for row in &params.stage_results {
        let Some(aid) = text_of(row.get("action_id")) else {
            continue;
        };
        if let Some((_, rows)) = results_by_action.iter_mut().find(|(id, _)| *id == aid) {
            rows.push(row.clone());
        } else {
            results_by_action.push((aid, vec![row.clone()]));
        }
    }

    let mut obs_by_action: HashMap<String, Vec<Value>> = HashMap::new();
    let mut obs_by_commit: HashMap<String, Vec<Value>> = HashMap::new();
    for observation in &params.hosted_observations {
        let Some(checks) = observation.get("checks").and_then(|value| value.as_array()) else {
            continue;
        };
        if truthy(observation.get("candidate_commit")) {
            obs_by_commit.insert(
                text_of(observation.get("candidate_commit")).unwrap_or_default(),
                checks.clone(),
            );
        }
        for check in checks {
            if check.is_object() && truthy(check.get("action_id")) {
                obs_by_action.insert(
                    text_of(check.get("action_id")).unwrap_or_default(),
                    checks.clone(),
                );
            }
        }
    }

    let mut runs: Vec<Value> = Vec::new();
    let mut seen_actions: std::collections::HashSet<String> = std::collections::HashSet::new();

    // 1. Authoritative stage_results runs.
    for (aid, rows) in &results_by_action {
        seen_actions.insert(aid.clone());
        let release = if rows[0].get("pipeline_scope") == Some(&json!("main")) {
            params.release_status.as_deref()
        } else {
            None
        };
        let events = events_by_action
            .iter()
            .find(|(id, _)| id == aid)
            .map(|(_, rows)| rows.as_slice())
            .unwrap_or(&[]);
        runs.push(build_run_from_stage_results(aid, rows, events, release));
    }

    // 2. Live/in-progress event runs not yet finalized.
    for (aid, evs) in &events_by_action {
        if seen_actions.contains(aid) {
            continue;
        }
        seen_actions.insert(aid.clone());
        let commit = evs.iter().find_map(|event| {
            if truthy(event.get("commit_sha")) {
                text_of(event.get("commit_sha"))
            } else {
                None
            }
        });
        let observation = obs_by_action.get(aid).cloned().or_else(|| {
            commit
                .as_ref()
                .and_then(|commit| obs_by_commit.get(commit).cloned())
        });
        runs.push(build_run_from_events_only(
            aid,
            evs,
            observation,
            None,
            params.now,
        ));
    }
    for (key, evs) in &events_by_build {
        let commit = evs.iter().find_map(|event| {
            if truthy(event.get("commit_sha")) {
                text_of(event.get("commit_sha"))
            } else {
                None
            }
        });
        if let Some(commit_text) = &commit {
            if runs.iter().any(|run| {
                text_of(run.get("commit_sha")).as_deref() == Some(commit_text)
                    && text_of(run.get("job_name")).as_deref() == Some(key.0.as_str())
            }) {
                continue;
            }
        }
        let observation = commit
            .as_ref()
            .and_then(|commit| obs_by_commit.get(commit).cloned());
        runs.push(build_run_from_events_only(
            &format!("{}#{}", key.0, key.1),
            evs,
            observation,
            None,
            params.now,
        ));
    }

    // 3. Post-merge main verification rows.
    for pm in &params.post_merge_runs {
        let aid = or_text(pm, &["post_merge_id", "action_id"]).unwrap_or_default();
        if aid.is_empty() || seen_actions.contains(&aid) {
            continue;
        }
        seen_actions.insert(aid.clone());
        let status_text = text_of(pm.get("status")).unwrap_or_else(|| "pending".to_string());
        let stage_status = match status_text.as_str() {
            "passed" => "passed",
            "failed" | "blocked" => "failed",
            "running" | "leased" => "running",
            _ => "waiting",
        };
        let catalog = logical_stage_catalog("main");
        let stages: Vec<Value> = catalog
            .iter()
            .map(|(sid, label)| {
                let status = if *sid == "portal-release" {
                    match params.release_status.as_deref() {
                        Some("activated" | "deployed" | "passed" | "completed") => "passed",
                        Some("failed" | "blocked") => "failed",
                        Some("running" | "activating" | "building" | "deploying") => "running",
                        _ => stage_status,
                    }
                } else {
                    stage_status
                };
                let mut stage = empty_stage(sid, label, status);
                stage["returncode"] = if stage_status == "passed" {
                    json!(0)
                } else {
                    Value::Null
                };
                stage["error_excerpt"] = if stage_status == "failed" {
                    pm.get("summary").cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                stage
            })
            .collect();
        let build_number = pm
            .get("receipt")
            .filter(|value| value.is_object())
            .and_then(|receipt| receipt.get("build_number").cloned())
            .unwrap_or(Value::Null);
        runs.push(json!({
            "run_id": aid,
            "action_id": aid,
            "job_name": "forge-main-post-merge",
            "build_number": build_number,
            "pipeline_scope": "main",
            "commit_sha": pm.get("merge_commit").cloned().unwrap_or(Value::Null),
            "branch_name": "main",
            "branch_scope": "main",
            "phase": if matches!(stage_status, "passed" | "failed") { "complete" } else if stage_status == "running" { "running" } else { "preparing" },
            "availability": if matches!(stage_status, "passed" | "failed") { "available" } else { "partial" },
            "status": stage_status,
            "started_at": pm.get("created_at").cloned().unwrap_or(Value::Null),
            "completed_at": if matches!(stage_status, "passed" | "failed") { pm.get("updated_at").cloned().unwrap_or(Value::Null) } else { Value::Null },
            "stages": stages,
        }));
    }

    // Order runs chronologically (branch runs before main runs,
    // then build number / timestamps), capped at the newest 8.
    fn run_sort_key(run: &Value) -> (f64, i64, i64, String) {
        let stamp = run
            .get("started_at")
            .filter(|value| truthy(Some(value)))
            .or_else(|| run.get("completed_at"))
            .and_then(as_utc)
            .unwrap_or(f64::NEG_INFINITY);
        (
            stamp,
            if run.get("pipeline_scope") == Some(&json!("branch")) {
                0
            } else {
                1
            },
            py_int(run.get("build_number"), 0),
            text_of(run.get("run_id")).unwrap_or_default(),
        )
    }
    runs.sort_by(|left, right| {
        let left = run_sort_key(left);
        let right = run_sort_key(right);
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
            .then_with(|| left.3.cmp(&right.3))
    });
    if runs.len() > MAX_CORRELATION_RUNS {
        runs = runs[runs.len() - MAX_CORRELATION_RUNS..].to_vec();
    }

    json!({
        "correlation_id": params.correlation_id,
        "branch_state": params.branch_state.unwrap_or(Value::Null),
        "waiting_on_branch_owner": params.waiting_on_branch_owner,
        "runs": runs,
    })
}
