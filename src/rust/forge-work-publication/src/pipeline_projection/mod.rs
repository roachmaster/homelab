//! Server-side Jenkins pipeline stage projection for the review
//! summary. Port of work_pipeline_projection.py.
//!
//! Builds the pipeline diagram data from the authoritative
//! records the review verdict is based on: the run's frozen
//! CiGatePlan (stage list), the run's lifecycle + stage events,
//! and the terminal hosted observation (verdict states). Never
//! invents a state: where the records disagree or a state cannot
//! be established, the availability state says so.
//!
//! Time convention: datetimes cross this port as epoch seconds
//! (f64) or ISO-8601 strings; `now` is epoch seconds. Python's
//! LOG.warning calls are omitted.

use serde_json::{json, Value};
use std::collections::HashMap;

use crate::ci_contract::{CiGateContractFactory, CiGatePlan, LEGACY_PROFILE, SCOPED_PROFILE};

/// The single native Jenkins job. Only its runs carry stage
/// events; the legacy exact job never emits them.
pub const NATIVE_JENKINS_JOB: &str = "forge-native-candidate";

/// Staleness bound for a started-but-uncompleted stage: the same
/// bound the verifier enforces (setup-ci.py
/// DEFAULT_TIMEOUT_SECONDS), measured from build_started.
pub const PIPELINE_STALENESS_TIMEOUT_SECONDS: f64 = 2700.0;

pub const MAX_CORRELATION_RUNS: usize = 8;
pub const MAX_CORRELATION_STAGES: usize = 16;
pub const MAX_SUB_PHASES: usize = 64;
pub const MAX_STAGE_TEST_CASES: usize = 64;

pub fn no_run() -> Value {
    json!({
        "pipeline_stages": [],
        "pipeline_availability": "no_run",
        "pipeline_phase": "unknown",
    })
}

/// A known recorded stage is an execution witness when optional lifecycle
/// emission is absent. An explicit start always retains priority; no event is
/// synthesized and unrelated/malformed stage records establish nothing.
pub(super) fn recorded_run_start(events: &[Value], logical_names: &[String]) -> Option<Value> {
    if events
        .iter()
        .any(|event| event["event_kind"] == "build_started")
    {
        return events
            .iter()
            .filter(|event| event["event_kind"] == "build_started")
            .find_map(|event| {
                event
                    .get("occurred_at")
                    .filter(|stamp| as_utc(stamp).is_some())
                    .cloned()
            });
    }
    events
        .iter()
        .filter(|event| {
            matches!(
                event["event_kind"].as_str(),
                Some("stage_started" | "stage_completed")
            ) && event["stage_name"]
                .as_str()
                .is_some_and(|name| logical_names.iter().any(|known| known == name))
        })
        .filter_map(|event| {
            Some((
                as_utc(event.get("occurred_at")?)?,
                event.get("occurred_at")?.clone(),
            ))
        })
        .min_by(|(left, _), (right, _)| left.total_cmp(right))
        .map(|(_, stamp)| stamp)
}

/// Identify the frozen CiGatePlan from an observation's check-name
/// set, or None when the set matches no frozen plan.
pub fn identify_plan(check_names: &[String]) -> Option<CiGatePlan> {
    let set: std::collections::HashSet<&str> =
        check_names.iter().map(|name| name.as_str()).collect();
    let selected: (&str, &str) = if set
        == ["source-preflight", "check", "in-memory-backend"]
            .into_iter()
            .collect()
    {
        (SCOPED_PROFILE, "detached")
    } else if set
        == ["check", "real-browser", "backend-suites"]
            .into_iter()
            .collect()
    {
        (SCOPED_PROFILE, "main")
    } else if set
        == ["check", "real-browser", "pr-fast-gate"]
            .into_iter()
            .collect()
    {
        (LEGACY_PROFILE, "detached")
    } else {
        return None;
    };
    CiGateContractFactory::new(selected.0)
        .ok()?
        .create()
        .plan(selected.1)
        .ok()
}

pub(super) fn as_utc(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => forge_work_worker::native_identity::iso_epoch_seconds(text),
        _ => None,
    }
}

pub(super) fn is_int(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Number(number)) if number.as_i64().is_some() || number.as_u64().is_some())
}

pub(super) fn int_of(value: Option<&Value>) -> Option<i64> {
    value.and_then(|value| value.as_i64())
}

pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

pub(super) fn text_of(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Bool(flag)) => Some(if *flag { "True" } else { "False" }.to_string()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    }
}

pub(super) fn sequence_of(row: &Value) -> i64 {
    // Python: row.get("sequence") or 0
    match row.get("sequence") {
        Some(value) if truthy(Some(value)) => int_of(Some(value)).unwrap_or(0),
        _ => 0,
    }
}

/// Keep only the events of the latest build in a commit-scoped
/// list.
pub fn select_latest_build_events(events: &[Value]) -> Vec<Value> {
    let events: Vec<Value> = events.to_vec();
    let numbers: Vec<i64> = events
        .iter()
        .filter_map(|row| {
            if is_int(row.get("build_number")) {
                int_of(row.get("build_number"))
            } else {
                None
            }
        })
        .collect();
    if !numbers.is_empty() {
        let latest = *numbers.iter().max().unwrap();
        let queue_ids: Vec<i64> = events
            .iter()
            .filter(|row| int_of(row.get("build_number")) == Some(latest))
            .filter_map(|row| {
                if is_int(row.get("queue_id")) {
                    int_of(row.get("queue_id"))
                } else {
                    None
                }
            })
            .collect();
        return events
            .into_iter()
            .filter(|row| {
                int_of(row.get("build_number")) == Some(latest)
                    || (row.get("build_number").is_none_or(|value| value.is_null())
                        && int_of(row.get("queue_id"))
                            .is_some_and(|queue| queue_ids.contains(&queue)))
            })
            .collect();
    }
    let queue_ids: Vec<i64> = events
        .iter()
        .filter_map(|row| {
            if is_int(row.get("queue_id")) {
                int_of(row.get("queue_id"))
            } else {
                None
            }
        })
        .collect();
    if !queue_ids.is_empty() {
        let latest_queue = *queue_ids.iter().max().unwrap();
        return events
            .into_iter()
            .filter(|row| int_of(row.get("queue_id")) == Some(latest_queue))
            .collect();
    }
    events
}

pub(super) fn phase_from_lifecycle(
    has_queued: bool,
    has_started: bool,
    completed: bool,
    terminal_observation: bool,
    stale: bool,
) -> &'static str {
    if completed || terminal_observation {
        "complete"
    } else if stale {
        "unknown"
    } else if has_started {
        "running"
    } else if has_queued {
        "preparing"
    } else {
        "unknown"
    }
}

pub struct ProjectStagesParams {
    pub plan: Option<CiGatePlan>,
    pub events: Vec<Value>,
    pub observation: Option<Vec<Value>>,
    pub findings: Vec<Value>,
    pub now: Option<f64>,
    pub timeout_seconds: f64,
    pub verification_unavailable: bool,
}

impl Default for ProjectStagesParams {
    fn default() -> Self {
        ProjectStagesParams {
            plan: None,
            events: Vec::new(),
            observation: None,
            findings: Vec::new(),
            now: None,
            timeout_seconds: PIPELINE_STALENESS_TIMEOUT_SECONDS,
            verification_unavailable: false,
        }
    }
}

/// Project pipeline stages, availability, and phase from the
/// records.
pub fn project_pipeline_stages(params: ProjectStagesParams) -> Value {
    let mut events = params.events;
    events.sort_by_key(sequence_of);
    let observation_checks: Vec<Value> = params.observation.clone().unwrap_or_default();
    if params.verification_unavailable {
        return json!({
            "pipeline_stages": [],
            "pipeline_availability": "stage_data_unavailable",
            "pipeline_phase": "unknown",
        });
    }
    let has_events = !events.is_empty();
    let has_observation = params.observation.is_some();
    if !has_events && !has_observation {
        return no_run();
    }
    let Some(plan) = &params.plan else {
        // A run exists but its stage list cannot be built: honest
        // no-detail.
        let completed = events
            .iter()
            .any(|row| row.get("event_kind") == Some(&json!("build_completed")));
        let has_started = events
            .iter()
            .any(|row| row.get("event_kind") == Some(&json!("build_started")));
        let has_queued = events
            .iter()
            .any(|row| row.get("event_kind") == Some(&json!("build_queued")));
        return json!({
            "pipeline_stages": [],
            "pipeline_availability": "stage_data_unavailable",
            "pipeline_phase": phase_from_lifecycle(has_queued, has_started, completed, false, false),
        });
    };

    let labels = plan.labels.clone();
    let names = plan.logical_checks.clone();
    let index_by_name: HashMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();
    let count = names.len();
    let mut started = vec![false; count];
    let mut completed_status: Vec<Option<&'static str>> = vec![None; count];
    let mut build_started_at: Option<f64> = None;
    let mut stage_witness_at: Option<f64> = None;
    let mut has_queued = false;
    let mut has_started = false;
    let mut completed_event: Option<Value> = None;
    for row in &events {
        let kind = row.get("event_kind").and_then(|value| value.as_str());
        match kind {
            Some("build_queued") => has_queued = true,
            Some("build_started") => {
                has_started = true;
                if build_started_at.is_none() {
                    build_started_at = row.get("occurred_at").and_then(as_utc);
                }
            }
            Some("build_completed") => completed_event = Some(row.clone()),
            Some("stage_started") | Some("stage_completed") => {
                let Some(index) = row
                    .get("stage_name")
                    .and_then(|value| value.as_str())
                    .and_then(|name| index_by_name.get(name).copied())
                else {
                    continue;
                };
                if let Some(witness) = row.get("occurred_at").and_then(as_utc) {
                    if stage_witness_at.is_none_or(|earliest| witness < earliest) {
                        stage_witness_at = Some(witness);
                    }
                }
                if kind == Some("stage_started") {
                    if completed_status[index].is_none() {
                        started[index] = true;
                    }
                } else {
                    let status = row.get("stage_status").and_then(|value| value.as_str());
                    if completed_status[index].is_none()
                        && matches!(status, Some("success") | Some("failure"))
                    {
                        completed_status[index] = Some(if status == Some("success") {
                            "passed"
                        } else {
                            "failed"
                        });
                        started[index] = true;
                    }
                }
            }
            _ => {}
        }
    }
    // Subsumption: sequential execution makes later events subsume
    // earlier ones. A start or completion event for stage N proves
    // stages before N completed PASSED. Subsumption never
    // overwrites an explicit completion and never invents a
    // FAILED.
    for index in 0..count {
        if started[index] || completed_status[index].is_some() {
            for status in completed_status.iter_mut().take(index) {
                if status.is_none() {
                    *status = Some("passed");
                }
            }
        }
    }

    if !has_started && stage_witness_at.is_some() {
        has_started = true;
        build_started_at = stage_witness_at;
    }

    let terminal_observation = !observation_checks.is_empty()
        && observation_checks.iter().all(|check| {
            matches!(
                check.get("status").and_then(|value| value.as_str()),
                Some("success") | Some("failure") | Some("skipped") | Some("cancelled")
            )
        });
    let mut observation_by_name: HashMap<String, Option<String>> = HashMap::new();
    for check in &observation_checks {
        if let Some(name) = check.get("name").and_then(|value| value.as_str()) {
            observation_by_name.insert(
                name.to_string(),
                check
                    .get("status")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            );
        }
    }
    let build_result = completed_event
        .as_ref()
        .and_then(|row| row.get("build_result"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let active = has_started && completed_event.is_none() && !terminal_observation;
    let current = params.now.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0)
    });
    let stale = active
        && build_started_at.is_some()
        && (current - build_started_at.unwrap()) > params.timeout_seconds;

    let mut running_index: Option<usize> = None;
    if active && !stale {
        for index in 0..count {
            if started[index] && completed_status[index].is_none() {
                running_index = Some(index);
                break;
            }
        }
    }
    let failed_index = completed_status
        .iter()
        .position(|status| *status == Some("failed"));

    let mut stages: Vec<Value> = Vec::new();
    let mut authoritative = 0usize;
    for index in 0..count {
        let status: &str = if let Some(done) = completed_status[index] {
            done
        } else if running_index == Some(index) {
            "running"
        } else if failed_index.is_some() && index > failed_index.unwrap() {
            "not_run"
        } else if running_index.is_some() && index > running_index.unwrap() {
            "waiting"
        } else {
            "unknown"
        };
        if status != "unknown" {
            authoritative += 1;
        }
        stages.push(json!({
            "id": names[index],
            "label": labels[index],
            "status": status,
            "finding_id": null,
            "finding_summary": null,
            "detail": null,
        }));
    }

    // Terminal override: once the final hosted observation exists,
    // terminal states come from it and override event-derived
    // states on disagreement.
    if terminal_observation {
        authoritative = 0;
        for stage in stages.iter_mut() {
            let observed = observation_by_name
                .get(stage["id"].as_str().unwrap_or_default())
                .cloned()
                .flatten();
            let mapped = match observed.as_deref() {
                Some("success") => Some("passed"),
                Some("failure") => Some("failed"),
                Some("skipped") => Some("not_run"),
                _ => None,
            };
            let Some(mapped) = mapped else {
                stage["status"] = json!("unknown");
                continue;
            };
            stage["status"] = json!(mapped);
            authoritative += 1;
        }
        if build_result.as_deref() == Some("aborted") {
            for stage in stages.iter_mut() {
                if stage["status"] == json!("failed") {
                    stage["detail"] = json!("interrupted by cancellation");
                    break;
                }
            }
        }
    }

    // Failed-stage finding references.
    let mut findings_by_check: HashMap<String, Value> = HashMap::new();
    for finding in &params.findings {
        if finding.is_object() && truthy(finding.get("check_id")) {
            let key = text_of(finding.get("check_id")).unwrap_or_default();
            findings_by_check
                .entry(key)
                .or_insert_with(|| finding.clone());
        }
    }
    for stage in stages.iter_mut() {
        if stage["status"] == json!("failed") {
            if let Some(finding) = findings_by_check.get(stage["id"].as_str().unwrap_or_default()) {
                stage["finding_id"] = finding.get("finding_id").cloned().unwrap_or(Value::Null);
                stage["finding_summary"] = finding.get("summary").cloned().unwrap_or(Value::Null);
            }
        }
    }

    let phase: &str = if terminal_observation || completed_event.is_some() {
        "complete"
    } else if running_index.is_some() {
        "running"
    } else if completed_status.iter().all(|status| status.is_some()) {
        "finalizing"
    } else if has_started {
        if started.iter().any(|flag| *flag)
            || completed_status.iter().any(|status| status.is_some())
        {
            if stale {
                "unknown"
            } else {
                "running"
            }
        } else if stale {
            "unknown"
        } else {
            "preparing"
        }
    } else if has_queued {
        "preparing"
    } else {
        "unknown"
    };

    let availability: &str = if !started.iter().any(|flag| *flag)
        && !completed_status.iter().any(|status| status.is_some())
        && !terminal_observation
    {
        "stage_data_unavailable"
    } else if authoritative == count {
        "available"
    } else if authoritative > 0 {
        "partial"
    } else {
        "stage_data_unavailable"
    };
    json!({
        "pipeline_stages": stages,
        "pipeline_availability": availability,
        "pipeline_phase": phase,
    })
}

mod cicd_runs;

pub use cicd_runs::{project_correlation_cicd, CorrelationParams};

#[cfg(test)]
mod tests;
