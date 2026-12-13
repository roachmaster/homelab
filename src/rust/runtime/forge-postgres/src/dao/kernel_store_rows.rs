//! Row decoders and timestamp conversions for `PgKernelStore`.

use crate::error::AdapterError;
use crate::io_client::DatabaseRow;
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    ArtifactBlob, KernelError, LifecycleKind, NodeRole, OrchestrationHead, OrchestrationStatus,
    OutboxRecord, SubEventPayload, SubEventRecord, VisibilityBoundary,
};
use serde_json::Value;
use uuid::Uuid;

pub(crate) fn ms_to_utc(ms: i64) -> Result<DateTime<Utc>, KernelError> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| KernelError::Validation(format!("unix timestamp out of range: {ms}ms")))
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
            _ => KernelError::Store(format!("[{}] {message}", state.as_deref().unwrap_or("sql"))),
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

pub(crate) fn validate_artifact_binding(
    referenced_sha: Option<&str>,
    supplied: Option<&ArtifactBlob>,
) -> Result<(), KernelError> {
    if let Some(art) = supplied {
        art.validate()?;
        if let Some(digest) = referenced_sha {
            if art.sha256 != digest {
                return Err(KernelError::Validation(format!(
                    "supplied artifact sha256 `{}` does not match command artifact_sha256 `{digest}`",
                    art.sha256
                )));
            }
        }
    }
    Ok(())
}

pub(crate) fn verify_artifact_entitlement_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    visibility_boundary: VisibilityBoundary,
    referenced_sha: Option<&str>,
    supplied: Option<&ArtifactBlob>,
) -> Result<(), KernelError> {
    validate_artifact_binding(referenced_sha, supplied)?;
    let Some(digest) = referenced_sha else {
        return Ok(());
    };
    if supplied.is_some() {
        return Ok(());
    }
    let boundary = visibility_boundary.as_str();
    let rows = tx
        .query_rows(
            "SELECT 1 AS entitled \
               FROM forge_kernel.artifacts a \
              WHERE a.sha256 = $1 \
                AND EXISTS ( \
                    SELECT 1 \
                      FROM forge_kernel.sub_events se \
                      JOIN forge_kernel.orchestrations o \
                        ON o.correlation_id = se.correlation_id \
                     WHERE se.artifact_sha256 = a.sha256 \
                       AND o.owner_id = $2 \
                       AND ($3 = 'internal' OR o.visibility_boundary = 'external') \
                ) \
              LIMIT 1",
            &[&digest, &owner_id, &boundary],
        )
        .map_err(map_adapter_err)?;
    if rows.is_empty() {
        return Err(KernelError::Unauthorized(format!(
            "store ({owner_id}, {boundary}) is not entitled to reference artifact `{digest}` without supplying matching bytes"
        )));
    }
    Ok(())
}

pub(crate) fn required_start_capability(actor_id: &str, node_name: &str) -> Option<&'static str> {
    if actor_id == "mcp.drive_packet" || node_name == "drive.packet_notified" {
        Some("drive.packet.notify")
    } else if actor_id == "forge_github_observer" {
        Some("git.github.event.ingest")
    } else if actor_id == "forge_branch_guardian" {
        Some("guardian.turn.claim")
    } else {
        None
    }
}

pub(crate) fn required_transition_capability(
    actor_id: &str,
    node_name: &str,
) -> Option<&'static str> {
    if actor_id == "forge-ci-verifier" || node_name.starts_with("stage1.") {
        Some(forge_work::kernel::STAGE1_VERIFY_CAPABILITY)
    } else if actor_id == "forge_branch_guardian" {
        Some("guardian.turn.settle")
    } else if actor_id == "mac.worker.mac-mini-drive-01" {
        if node_name == "drive.packet_leased" {
            Some("drive.packet.claim")
        } else {
            Some("drive.packet.settle")
        }
    } else {
        None
    }
}

pub(crate) fn verify_principal_enrolled_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    visibility_boundary: VisibilityBoundary,
    project_alias: &str,
    actor_id: &str,
    capability: Option<&str>,
) -> Result<(), KernelError> {
    let boundary = visibility_boundary.as_str();
    let rows = tx
        .query_rows(
            "SELECT 1 \
               FROM forge_kernel.principals p \
               JOIN forge_kernel.capability_grants g \
                 ON g.principal_id = p.principal_id \
              WHERE p.principal_id = $1 \
                AND p.owner_id = $2 \
                AND p.active = true \
                AND g.owner_id = $2 \
                AND g.project_alias = $3 \
                AND ($4::text IS NULL OR g.capability = $4) \
                AND g.revoked_at IS NULL \
                AND (g.expires_at IS NULL OR g.expires_at > pg_catalog.clock_timestamp()) \
                AND ($5 = 'internal' OR (p.visibility_boundary = 'external' AND g.visibility_boundary = 'external')) \
              LIMIT 1",
            &[&actor_id, &owner_id, &project_alias, &capability, &boundary],
        )
        .map_err(map_adapter_err)?;
    if rows.is_empty() {
        return Err(KernelError::Unauthorized(format!(
            "principal `{actor_id}` is not enrolled with an active capability grant for `{project_alias}`"
        )));
    }
    Ok(())
}
