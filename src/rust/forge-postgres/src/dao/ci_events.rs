//! Binds Jenkins event, delivery, and notification statements in the caller's transaction.

use chrono::{DateTime, Utc};
use forge_ci_common::{
    events::JenkinsEventEmit,
    store::{JenkinsStoreError, NOTIFY_CHANNEL},
};
use serde_json::Value;
use uuid::Uuid;

use super::ci_event_transaction::db;
use crate::io_client::DatabaseRow;
use crate::tx::Tx;

pub(crate) struct EventInsert<'a> {
    pub owner: &'a str,
    pub sequence: i64,
    pub event: &'a JenkinsEventEmit,
    pub build_number: Option<i32>,
    pub duration_ms: Option<i32>,
    pub occurred_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub action_id: Option<Uuid>,
    pub digest: &'a str,
}

pub(crate) fn existing(
    tx: &mut Tx,
    owner: &str,
    event: &JenkinsEventEmit,
) -> Result<Option<Value>, JenkinsStoreError> {
    let rows = db(tx.query_rows(
        "SELECT to_jsonb(e) AS j FROM forge_agent.jenkins_events e \
         WHERE owner_id = $1 AND project_alias = $2 AND jenkins_instance = $3 AND delivery_id = $4",
        &[
            &owner,
            &event.project_alias,
            &event.jenkins_instance,
            &event.delivery_id,
        ],
    ))?;
    Ok(rows.first().map(|row| row.get("j")))
}

pub(crate) fn delivery_count(tx: &mut Tx, event_id: Uuid) -> Result<i64, JenkinsStoreError> {
    let rows = db(tx.query_rows(
        "SELECT count(*) AS count FROM forge_agent.jenkins_event_deliveries WHERE event_id = $1::uuid",
        &[&event_id],
    ))?;
    Ok(rows.first().map(|row| row.get("count")).unwrap_or(0))
}

pub(crate) fn pending_count(tx: &mut Tx, owner: &str) -> Result<i64, JenkinsStoreError> {
    let rows = db(tx.query_rows(
        "SELECT count(*) AS pending_count FROM forge_agent.jenkins_event_deliveries \
         WHERE owner_id = $1 AND status IN ('pending', 'leased', 'failed')",
        &[&owner],
    ))?;
    Ok(rows
        .first()
        .map(|row| row.get("pending_count"))
        .unwrap_or(0))
}

pub(crate) fn next_sequence(
    tx: &mut Tx,
    owner: &str,
    project: &str,
) -> Result<i64, JenkinsStoreError> {
    let rows = db(tx.query_rows(
        "SELECT coalesce(max(sequence), 0) + 1 AS next_seq FROM forge_agent.jenkins_events \
         WHERE owner_id = $1 AND project_alias = $2",
        &[&owner, &project],
    ))?;
    Ok(rows.first().map(|row| row.get("next_seq")).unwrap_or(1))
}

pub(crate) fn insert(
    tx: &mut Tx,
    input: &EventInsert<'_>,
) -> Result<DatabaseRow, JenkinsStoreError> {
    let event = input.event;
    let build_result = event.build_result.map(|result| result.value());
    let stage_status = event.stage_status.map(|status| status.value());
    let rows = db(tx.query_rows(
        "INSERT INTO forge_agent.jenkins_events (\
            owner_id, project_alias, sequence, jenkins_instance, job_name, delivery_id, \
            event_kind, build_number, queue_id, commit_sha, branch, build_result, \
            stage_name, stage_status, duration_ms, build_url, summary, \
            correlation_id, occurred_at, payload_sha256, \
            actor, backfilled, reconciled, completion_time_estimated, started_at, \
            action_id, branch_scope) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
            $18, $19::timestamptz, $20, $21, $22, $23, $24, $25::timestamptz, $26::uuid, $27) \
         RETURNING event_id::text AS event_id, project_alias, sequence, payload_sha256",
        &[
            &input.owner,
            &event.project_alias,
            &input.sequence,
            &event.jenkins_instance,
            &event.job_name,
            &event.delivery_id,
            &event.event_kind.value(),
            &input.build_number,
            &event.queue_id,
            &event.commit_sha,
            &event.branch,
            &build_result,
            &event.stage_name,
            &stage_status,
            &input.duration_ms,
            &event.build_url,
            &event.summary,
            &event.correlation_id,
            &input.occurred_at,
            &input.digest,
            &event.actor,
            &event.backfilled,
            &event.reconciled,
            &event.completion_time_estimated,
            &input.started_at,
            &input.action_id,
            &event.branch_scope,
        ],
    ))?;
    rows.into_iter()
        .next()
        .ok_or_else(|| JenkinsStoreError::Unavailable("emit insert returned no row".into()))
}

pub(crate) fn enqueue(
    tx: &mut Tx,
    input: &EventInsert<'_>,
    event_id: Uuid,
    consumer: &str,
    max_attempts: i32,
) -> Result<(), JenkinsStoreError> {
    db(tx.execute_count(
        "INSERT INTO forge_agent.jenkins_event_deliveries (\
            event_id, owner_id, project_alias, event_sequence, \
            consumer_name, status, max_attempts) \
         VALUES ($1::uuid, $2, $3, $4, $5, 'pending', $6)",
        &[
            &event_id,
            &input.owner,
            &input.event.project_alias,
            &input.sequence,
            &consumer,
            &max_attempts,
        ],
    ))?;
    Ok(())
}

pub(crate) fn notify(tx: &mut Tx) -> Result<(), JenkinsStoreError> {
    db(tx.execute_count("SELECT pg_catalog.pg_notify($1, '')", &[&NOTIFY_CHANNEL]))?;
    Ok(())
}
