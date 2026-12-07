//! Prepared reads and sequence-fenced writes of Jenkins observations.

use chrono::{DateTime, Utc};
use forge_ci_common::{events::JenkinsEventRecord, store::JenkinsStoreError};
use serde_json::Value;
use uuid::Uuid;

use super::ci_event_transaction::db;
use crate::tx::Tx;

pub(crate) struct ObservationWrite<'a> {
    pub owner: &'a str,
    pub key: &'a str,
    pub event_id: Uuid,
    pub event: &'a JenkinsEventRecord,
    pub build_number: Option<i32>,
    pub duration_ms: Option<i32>,
    pub occurred_at: DateTime<Utc>,
}

pub(crate) fn upsert(tx: &mut Tx, input: &ObservationWrite<'_>) -> Result<bool, JenkinsStoreError> {
    let event = input.event;
    let build_result = event.build_result.map(|result| result.value());
    let stage_status = event.stage_status.map(|status| status.value());
    let rows = db(tx.query_rows(
                "INSERT INTO forge_agent.jenkins_observations (\
                    owner_id, project_alias, jenkins_instance, job_name, observation_key, \
                    build_number, queue_id, last_event_id, last_event_sequence, last_event_kind, \
                    commit_sha, branch, build_result, stage_name, stage_status, \
                    duration_ms, build_url, summary, occurred_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                    $16, $17, $18, $19::timestamptz, clock_timestamp()) \
                 ON CONFLICT (owner_id, project_alias, jenkins_instance, job_name, observation_key) \
                 DO UPDATE SET \
                    build_number = COALESCE(EXCLUDED.build_number, forge_agent.jenkins_observations.build_number), \
                    queue_id = COALESCE(EXCLUDED.queue_id, forge_agent.jenkins_observations.queue_id), \
                    last_event_id = EXCLUDED.last_event_id, \
                    last_event_sequence = EXCLUDED.last_event_sequence, \
                    last_event_kind = EXCLUDED.last_event_kind, \
                    commit_sha = COALESCE(EXCLUDED.commit_sha, forge_agent.jenkins_observations.commit_sha), \
                    branch = COALESCE(EXCLUDED.branch, forge_agent.jenkins_observations.branch), \
                    build_result = COALESCE(EXCLUDED.build_result, forge_agent.jenkins_observations.build_result), \
                    stage_name = EXCLUDED.stage_name, \
                    stage_status = EXCLUDED.stage_status, \
                    duration_ms = COALESCE(EXCLUDED.duration_ms, forge_agent.jenkins_observations.duration_ms), \
                    build_url = COALESCE(EXCLUDED.build_url, forge_agent.jenkins_observations.build_url), \
                    summary = EXCLUDED.summary, \
                    occurred_at = EXCLUDED.occurred_at, \
                    updated_at = clock_timestamp() \
                 WHERE EXCLUDED.last_event_sequence > forge_agent.jenkins_observations.last_event_sequence \
                 RETURNING last_event_id, last_event_sequence, observation_key",
                &[
                    &input.owner,
                    &event.project_alias,
                    &event.jenkins_instance,
                    &event.job_name,
                    &input.key,
                    &input.build_number,
                    &event.queue_id,
                    &input.event_id,
                    &event.sequence,
                    &event.event_kind.value(),
                    &event.commit_sha,
                    &event.branch,
                    &build_result,
                    &event.stage_name,
                    &stage_status,
                    &input.duration_ms,
                    &event.build_url,
                    &event.summary,
                    &input.occurred_at,
                ],
            ))?;
    Ok(!rows.is_empty())
}

pub(crate) fn get(
    tx: &mut Tx,
    owner: &str,
    project_alias: &str,
    jenkins_instance: &str,
    job_name: &str,
    observation_key: &str,
) -> Result<Option<Value>, JenkinsStoreError> {
    let rows = db(tx.query_rows(
        "SELECT to_jsonb(o) AS j FROM forge_agent.jenkins_observations o \
                 WHERE owner_id = $1 AND project_alias = $2 AND jenkins_instance = $3 \
                   AND job_name = $4 AND observation_key = $5",
        &[
            &owner,
            &project_alias,
            &jenkins_instance,
            &job_name,
            &observation_key,
        ],
    ))?;
    Ok(rows.first().map(|row| row.get("j")))
}
