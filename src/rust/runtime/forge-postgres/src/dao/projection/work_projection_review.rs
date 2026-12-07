//! Bounded retained review read model; flags never confer review authority.
use super::{work_projection_cicd::rows, work_projection_queries as queries};
use crate::{tx::Tx, work_common::work_err, work_store::PgWorkStore};
use forge_work::WorkError;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use uuid::Uuid;

fn bounded(text: &str, maximum: usize) -> &str {
    let mut end = text.len().min(maximum);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
pub(crate) struct ReviewBinding<'a> {
    pub project: &'a str,
    pub task: Uuid,
    pub status: &'a str,
    pub attempt: Option<Uuid>,
    pub retry: Option<&'a Value>,
}
pub(crate) fn review(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    task: ReviewBinding<'_>,
) -> Result<Option<Value>, WorkError> {
    let flags=rows(tx,"SELECT review_required,auto_repair,parent_task_id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",&[&store.owner,&task.project,&task.task])?;
    let Some(flags) = flags.first() else {
        return Ok(None);
    };
    if flags["review_required"]!=true && !tx.call_bool("SELECT EXISTS(SELECT FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3)",&[&store.owner,&task.project,&task.task]).map_err(work_err)? {return Ok(None);}
    let fallback = i32::try_from(forge_work::retry_policy::AGENT_RETRY_LIMIT)
        .map_err(|_| WorkError::store("Invalid review retry bound"))?;
    let reviews = rows(
        tx,
        queries::REVIEW_WITH_MAX_ROUNDS,
        &[&fallback, &store.owner, &task.project, &task.task],
    )?;
    let row = reviews.first();
    let green = if let Some(attempt) = task.attempt {
        tx.call_scalar::<bool>(
            queries::PUBLICATION_REQUIRED_GREEN,
            &[&store.owner, &task.project, &task.task, &attempt],
        )
        .map_err(work_err)?
        .unwrap_or(false)
    } else {
        false
    };
    let mut value = review_view(flags, row, &task, green)?;
    let pipeline = pipeline(tx, store, task.project, row)?;
    if let Some(fields) = pipeline.as_object() {
        for (key, field) in fields {
            value[key] = field.clone();
        }
    }
    Ok(Some(value))
}
fn review_view(
    flags: &Value,
    row: Option<&Value>,
    task: &ReviewBinding<'_>,
    green: bool,
) -> Result<Value, WorkError> {
    let mut value = json!({"stage":"waiting_for_result","review_id":null,"feedback_id":null,"round":0,"max_rounds":forge_work::retry_policy::AGENT_RETRY_LIMIT,"open_findings":0,"verified_findings":0,"latest_check_status":null,"toolchain":null,"handoff_reason":null,"source_attempt_id":task.attempt.map(|id|id.to_string()),"candidate_commit":null,"workspace_digest":null,"gate_manifest_sha256":null,"required_hosted_green":green,"can_accept":false,"can_repair":false,"can_retry":false,"auto_repair":flags["auto_repair"],"findings":[],"repair_task_id":null,"parent_task_id":flags["parent_task_id"]});
    if let Some(row) = row {
        let mut verified = BTreeSet::new();
        for values in [
            &row["verified_finding_ids"],
            &row["owner_decision"]["verified_finding_ids"],
        ] {
            if let Some(values) = values.as_array() {
                for id in values.iter().filter_map(Value::as_str) {
                    verified.insert(id.to_string());
                }
            }
        }
        let mut open = BTreeSet::new();
        let mut findings = Vec::new();
        let retained = forge_work::feedback::validate_findings(&row["findings"], false)
            .map_err(|_| WorkError::store("Retained review findings invalid"))?;
        for finding in &retained {
            let id = finding["finding_id"]
                .as_str()
                .ok_or_else(|| WorkError::store("Review finding identity unavailable"))?;
            if finding["status"].as_str().unwrap_or("open") == "open" && !verified.contains(id) {
                open.insert(id.to_string());
            }
            let mut finding = finding.clone();
            if verified.contains(id) {
                finding["status"] = json!("verified");
            }
            findings.push(finding);
        }
        let status = row["status"].as_str().unwrap_or_default();
        let phase = row["phase"].as_str().unwrap_or_default();
        let pending = matches!(status, "pending" | "checking");
        let mut stage = if phase == "hosted" && pending {
            "waiting_hosted"
        } else if status == "awaiting_review" {
            "awaiting_decision"
        } else {
            status
        };
        let mut check = if row["verification"]["checks_passed"] == true {
            "passed"
        } else if pending {
            "running"
        } else {
            "failed"
        };
        if phase == "hosted" {
            check = if green {
                "passed"
            } else if pending || row["verification"]["hosted_status"] == "pending" {
                "running"
            } else {
                "failed"
            };
            if row["reason"] == "hosted_wait_exhausted" {
                check = "failed";
            }
        }
        if status == "approved" && !green {
            stage = "waiting_hosted";
        }
        for key in [
            "review_id",
            "feedback_id",
            "repair_task_id",
            "candidate_commit",
            "workspace_digest",
            "gate_manifest_sha256",
            "round",
            "max_rounds",
        ] {
            value[key] = row[key].clone();
        }
        value["stage"] = json!(stage);
        value["findings"] = json!(findings);
        value["open_findings"] = json!(open.len());
        value["verified_findings"] = json!(verified.len());
        value["latest_check_status"] = json!(check);
        value["toolchain"] = row["verification"]["toolchain"].clone();
        value["handoff_reason"] = json!(row["reason"]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(|text| bounded(text, 2048)));
        value["source_attempt_id"] = row["attempt_id"].clone();
        value["can_accept"] = json!(green && task.status == "awaiting_review");
        value["can_repair"] = json!(
            matches!(task.status, "completed" | "awaiting_review")
                && !row["candidate_commit"].is_null()
                && row["round"]
                    .as_i64()
                    .zip(row["max_rounds"].as_i64())
                    .is_some_and(|(round, limit)| round < limit)
        );
        value["can_retry"] = json!(
            task.status == "awaiting_review"
                && matches!(
                    status,
                    "handoff" | "retry_infrastructure" | "needs_reconcile"
                )
        );
    }
    if let Some(retry) = task.retry {
        value["retry_event"] = retry.clone();
        value["can_repair"] = json!(
            matches!(task.status, "completed" | "awaiting_review")
                && row.is_some_and(|row| !row["candidate_commit"].is_null())
                && retry["status"] == "open"
                && retry["used"]
                    .as_i64()
                    .zip(retry["limit"].as_i64())
                    .is_some_and(|(used, limit)| used < limit)
        );
    }
    Ok(value)
}

fn pipeline(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    project: &str,
    review: Option<&Value>,
) -> Result<Value, WorkError> {
    use forge_work::publication::pipeline_projection::{
        self, ProjectStagesParams, NATIVE_JENKINS_JOB,
    };
    let Some(review) = review.filter(|review| review["candidate_commit"].is_string()) else {
        return Ok(pipeline_projection::no_run());
    };
    let candidate = review["candidate_commit"].as_str().unwrap_or_default();
    let mut observation = None;
    if let Some(publication) = review["source_publication_id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
    {
        observation=tx.call_json("SELECT checks FROM forge_agent.coding_hosted_checks WHERE owner_id=$1 AND project_alias=$2 AND publication_id=$3 AND candidate_commit=$4 ORDER BY observed_at DESC,observation_id DESC LIMIT 1",&[&store.owner,&project,&publication,&candidate]).map_err(work_err)?.and_then(|value|value.as_array().cloned());
    }
    let plan = observation.as_ref().and_then(|checks| {
        pipeline_projection::identify_plan(
            &checks
                .iter()
                .filter_map(|check| check["name"].as_str().map(str::to_string))
                .collect::<Vec<_>>(),
        )
    });
    let events=rows(tx,"SELECT event_kind,build_number,queue_id,commit_sha,build_result,stage_name,stage_status,occurred_at,sequence FROM forge_agent.jenkins_events WHERE owner_id=$1 AND project_alias=$2 AND job_name=$3 AND commit_sha=$4 ORDER BY sequence",&[&store.owner,&project,&NATIVE_JENKINS_JOB,&candidate])?;
    let now = tx
        .call_scalar::<f64>(
            "SELECT extract(epoch FROM clock_timestamp())::double precision",
            &[],
        )
        .map_err(work_err)?;
    Ok(pipeline_projection::project_pipeline_stages(
        ProjectStagesParams {
            plan,
            events: pipeline_projection::select_latest_build_events(&events),
            observation,
            findings: review["findings"].as_array().cloned().unwrap_or_default(),
            now,
            verification_unavailable: review["reason"] == "hosted_wait_exhausted",
            ..ProjectStagesParams::default()
        },
    ))
}

#[cfg(test)]
#[path = "tests/work_projection_review.rs"]
mod tests;
