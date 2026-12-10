//! Row decoders and timestamp conversions for `PgKernelStore`.

use crate::error::AdapterError;
use crate::io_client::DatabaseRow;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    KernelError, LifecycleKind, NodeRole, OrchestrationHead, OrchestrationStatus, OutboxRecord,
    SubEventPayload, SubEventRecord, VisibilityBoundary,
};
use serde_json::Value;
use uuid::Uuid;

pub(crate) fn ms_to_utc(ms: i64) -> Result<DateTime<Utc>, KernelError> {
    DateTime::from_timestamp_millis(ms).ok_or_else(|| {
        KernelError::Validation(format!("unix timestamp out of range: {ms}ms"))
    })
}

pub(crate) fn map_adapter_err(err: AdapterError) -> KernelError {
    match err {
        AdapterError::AccessDenied(m) => KernelError::Unauthorized(m),
        AdapterError::LeaseExpired(m) | AdapterError::OutcomeConflict(m) => {
            KernelError::Conflict(m)
        }
        AdapterError::ResultMismatch(m) => KernelError::Validation(m),
        AdapterError::Unavailable(m) | AdapterError::Protocol(m) => KernelError::Store(m),
        AdapterError::Sql { state, message } => match state.as_deref() {
            Some("42501") => KernelError::Unauthorized(message),
            Some("23505" | "40001" | "40P01") => KernelError::Conflict(message),
            Some("23503" | "23514" | "22023") => KernelError::Validation(message),
            _ => KernelError::Store(format!(
                "[{}] {message}",
                state.as_deref().unwrap_or("sql")
            )),
        },
    }
}

pub(crate) fn decode_head(row: &DatabaseRow) -> Result<OrchestrationHead, KernelError> {
    let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
    let lifecycle_raw: String = row.try_get("lifecycle_kind").map_err(col)?;
    let boundary_raw: String = row.try_get("visibility_boundary").map_err(col)?;
    let status_raw: String = row.try_get("status").map_err(col)?;
    let lease_exp: Option<DateTime<Utc>> = row.try_get("lease_expires_at").map_err(col)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(col)?;
    let updated_at: DateTime<Utc> = row.try_get("updated_at").map_err(col)?;
    let completed_at: Option<DateTime<Utc>> = row.try_get("completed_at").map_err(col)?;

    Ok(OrchestrationHead {
        correlation_id: row.try_get("correlation_id").map_err(col)?,
        parent_correlation_id: row.try_get("parent_correlation_id").map_err(col)?,
        owner_id: row.try_get("owner_id").map_err(col)?,
        project_alias: row.try_get("project_alias").map_err(col)?,
        lifecycle_kind: LifecycleKind::parse(&lifecycle_raw)?,
        visibility_boundary: VisibilityBoundary::parse(&boundary_raw)?,
        current_stage: row.try_get("current_stage").map_err(col)?,
        status: OrchestrationStatus::parse(&status_raw)?,
        assigned_queue: row.try_get("assigned_queue").map_err(col)?,
        lease_holder: row.try_get("lease_holder").map_err(col)?,
        lease_token: row.try_get("lease_token").map_err(col)?,
        lease_expires_at_ms: lease_exp.map(|dt| dt.timestamp_millis()),
        version: row.try_get("version").map_err(col)?,
        last_seq: row.try_get("last_seq").map_err(col)?,
        policy_digest: row.try_get("policy_digest").map_err(col)?,
        overview: row.try_get("overview").map_err(col)?,
        created_at_ms: created_at.timestamp_millis(),
        updated_at_ms: updated_at.timestamp_millis(),
        completed_at_ms: completed_at.map(|dt| dt.timestamp_millis()),
    })
}

pub(crate) fn decode_sub_event(row: &DatabaseRow) -> Result<SubEventRecord, KernelError> {
    let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
    let role_raw: String = row.try_get("node_role").map_err(col)?;
    let node_kind: String = row.try_get("node_kind").map_err(col)?;
    let payload_val: Value = row.try_get("payload").map_err(col)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(col)?;
    let payload = SubEventPayload::from_json_value(&node_kind, &payload_val)?;
    let node_role = NodeRole::parse(&role_raw)?;
    if payload.node_role() != node_role {
        return Err(KernelError::PayloadCodec(format!(
            "sub_event role `{role_raw}` disagrees with payload kind `{node_kind}`"
        )));
    }
    let causation_ids: Vec<Uuid> = row.try_get("causation_ids").map_err(col)?;

    Ok(SubEventRecord {
        correlation_id: row.try_get("correlation_id").map_err(col)?,
        seq: row.try_get("seq").map_err(col)?,
        sub_event_id: row.try_get("sub_event_id").map_err(col)?,
        node_role,
        node_kind,
        node_name: row.try_get("node_name").map_err(col)?,
        actor_id: row.try_get("actor_id").map_err(col)?,
        idempotency_key: row.try_get("idempotency_key").map_err(col)?,
        causation_ids,
        artifact_sha256: row.try_get("artifact_sha256").map_err(col)?,
        payload,
        created_at_ms: created_at.timestamp_millis(),
    })
}

pub(crate) fn decode_outbox(row: &DatabaseRow) -> Result<OutboxRecord, KernelError> {
    let col = |e: crate::io_client::ColumnError| KernelError::Store(e.to_string());
    let reserved_until: Option<DateTime<Utc>> = row.try_get("reserved_until").map_err(col)?;
    let confirmed_at: Option<DateTime<Utc>> = row.try_get("confirmed_at").map_err(col)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(col)?;

    Ok(OutboxRecord {
        outbox_seq: row.try_get("outbox_seq").map_err(col)?,
        owner_id: row.try_get("owner_id").map_err(col)?,
        correlation_id: row.try_get("correlation_id").map_err(col)?,
        sub_event_id: row.try_get("sub_event_id").map_err(col)?,
        stream_name: row.try_get("stream_name").map_err(col)?,
        subject: row.try_get("subject").map_err(col)?,
        payload: row.try_get("payload").map_err(col)?,
        relay_session: row.try_get("relay_session").map_err(col)?,
        reserved_until_ms: reserved_until.map(|dt| dt.timestamp_millis()),
        confirmed_at_ms: confirmed_at.map(|dt| dt.timestamp_millis()),
        created_at_ms: created_at.timestamp_millis(),
    })
}
