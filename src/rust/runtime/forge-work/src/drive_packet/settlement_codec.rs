//! Strict JSON codecs for `drive.packet.claim` and `drive.packet.settle` dispatch envelopes.

use super::settlement_types::{
    DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketClaimedJob,
    DrivePacketSettleInput, DrivePacketSettleOutcome, DrivePacketSettled, DrivePacketStepLog,
};
use super::types::{DrivePacketCommand, DrivePacketError, DrivePacketManifest};
use serde_json::{json, Map, Value};
use uuid::Uuid;

const CLAIM_KEYS: [&str; 7] = [
    "kind",
    "request_id",
    "worker_id",
    "lease_token",
    "lease_ttl_secs",
    "target_correlation_id",
    "idempotency_key",
];

const SETTLE_KEYS: [&str; 17] = [
    "kind",
    "request_id",
    "worker_id",
    "correlation_id",
    "lease_token",
    "expected_version",
    "expected_last_seq",
    "idempotency_key",
    "status",
    "final_stage",
    "verified_file_name",
    "verified_sha256",
    "pushed_branch",
    "result_revision",
    "main_updated",
    "summary",
    "steps",
];

const SETTLE_FAILED_KEYS: [&str; 13] = [
    "kind",
    "request_id",
    "worker_id",
    "correlation_id",
    "lease_token",
    "expected_version",
    "expected_last_seq",
    "idempotency_key",
    "status",
    "final_stage",
    "error_code",
    "detail",
    "steps",
];

pub(crate) fn decode_claim(
    correlation: &str,
    obj: &Map<String, Value>,
) -> Result<DrivePacketCommand, DrivePacketError> {
    reject_unknown_keys(obj, &CLAIM_KEYS, "drive_packet_claim")?;
    let kind = req_str(obj, "kind")?;
    if kind != "drive_packet_claim" {
        return Err(DrivePacketError::invalid(
            "payload kind does not match Forge-Destination drive.packet.claim",
        ));
    }
    let request_id = req_str(obj, "request_id")?;
    if request_id != correlation {
        return Err(DrivePacketError::invalid(
            "payload request_id must match Forge-Request-Id header",
        ));
    }
    let input = DrivePacketClaimInput {
        request_id,
        worker_id: req_str(obj, "worker_id")?,
        lease_token: req_uuid(obj, "lease_token")?,
        lease_ttl_secs: req_u64(obj, "lease_ttl_secs")?,
        target_correlation_id: opt_uuid(obj, "target_correlation_id")?,
        idempotency_key: req_str(obj, "idempotency_key")?,
    }
    .normalize_and_validate()?;
    Ok(DrivePacketCommand::Claim(input))
}

pub(crate) fn decode_settle(
    correlation: &str,
    obj: &Map<String, Value>,
) -> Result<DrivePacketCommand, DrivePacketError> {
    let kind = req_str(obj, "kind")?;
    if kind != "drive_packet_settle" {
        return Err(DrivePacketError::invalid(
            "payload kind does not match Forge-Destination drive.packet.settle",
        ));
    }
    let request_id = req_str(obj, "request_id")?;
    if request_id != correlation {
        return Err(DrivePacketError::invalid(
            "payload request_id must match Forge-Request-Id header",
        ));
    }
    let status = req_str(obj, "status")?;
    let outcome = match status.as_str() {
        "succeeded" => {
            reject_unknown_keys(obj, &SETTLE_KEYS, "drive_packet_settle(succeeded)")?;
            DrivePacketSettleOutcome::Succeeded {
                final_stage: req_str(obj, "final_stage")?,
                verified_file_name: req_str(obj, "verified_file_name")?,
                verified_sha256: req_str(obj, "verified_sha256")?,
                pushed_branch: opt_str(obj, "pushed_branch")?,
                result_revision: opt_str(obj, "result_revision")?,
                main_updated: req_bool(obj, "main_updated")?,
                summary: req_str(obj, "summary")?,
                steps: decode_steps(obj)?,
            }
        }
        "failed" => {
            reject_unknown_keys(obj, &SETTLE_FAILED_KEYS, "drive_packet_settle(failed)")?;
            DrivePacketSettleOutcome::Failed {
                final_stage: req_str(obj, "final_stage")?,
                error_code: req_str(obj, "error_code")?,
                detail: req_str(obj, "detail")?,
                steps: decode_steps(obj)?,
            }
        }
        _ => {
            return Err(DrivePacketError::invalid(
                "settle status must be `succeeded` or `failed`",
            ))
        }
    };
    let input = DrivePacketSettleInput {
        request_id,
        worker_id: req_str(obj, "worker_id")?,
        correlation_id: req_uuid(obj, "correlation_id")?,
        lease_token: req_uuid(obj, "lease_token")?,
        expected_version: req_i64(obj, "expected_version")?,
        expected_last_seq: req_i64(obj, "expected_last_seq")?,
        idempotency_key: req_str(obj, "idempotency_key")?,
        outcome,
    }
    .normalize_and_validate()?;
    Ok(DrivePacketCommand::Settle(input))
}

/// Encode a `DrivePacketClaimInput` JSON body for `POST /forge/v1/dispatch`.
pub fn encode_claim_request(input: &DrivePacketClaimInput) -> Value {
    json!({
        "kind": "drive_packet_claim",
        "request_id": input.request_id,
        "worker_id": input.worker_id,
        "lease_token": input.lease_token.to_string(),
        "lease_ttl_secs": input.lease_ttl_secs,
        "target_correlation_id": input.target_correlation_id.map(|id| id.to_string()),
        "idempotency_key": input.idempotency_key,
    })
}

/// Encode a `DrivePacketSettleInput` JSON body for `POST /forge/v1/dispatch`.
pub fn encode_settle_request(input: &DrivePacketSettleInput) -> Value {
    match &input.outcome {
        DrivePacketSettleOutcome::Succeeded {
            final_stage,
            verified_file_name,
            verified_sha256,
            pushed_branch,
            result_revision,
            main_updated,
            summary,
            steps,
        } => json!({
            "kind": "drive_packet_settle",
            "request_id": input.request_id,
            "worker_id": input.worker_id,
            "correlation_id": input.correlation_id.to_string(),
            "lease_token": input.lease_token.to_string(),
            "expected_version": input.expected_version,
            "expected_last_seq": input.expected_last_seq,
            "idempotency_key": input.idempotency_key,
            "status": "succeeded",
            "final_stage": final_stage,
            "verified_file_name": verified_file_name,
            "verified_sha256": verified_sha256,
            "pushed_branch": pushed_branch,
            "result_revision": result_revision,
            "main_updated": main_updated,
            "summary": summary,
            "steps": steps.iter().map(DrivePacketStepLog::to_json_value).collect::<Vec<_>>(),
        }),
        DrivePacketSettleOutcome::Failed {
            final_stage,
            error_code,
            detail,
            steps,
        } => json!({
            "kind": "drive_packet_settle",
            "request_id": input.request_id,
            "worker_id": input.worker_id,
            "correlation_id": input.correlation_id.to_string(),
            "lease_token": input.lease_token.to_string(),
            "expected_version": input.expected_version,
            "expected_last_seq": input.expected_last_seq,
            "idempotency_key": input.idempotency_key,
            "status": "failed",
            "final_stage": final_stage,
            "error_code": error_code,
            "detail": detail,
            "steps": steps.iter().map(DrivePacketStepLog::to_json_value).collect::<Vec<_>>(),
        }),
    }
}

pub(crate) fn claimed_response(
    request_id: &str,
    disposition: &DrivePacketClaimDisposition,
) -> (u16, Value) {
    let event = match disposition {
        DrivePacketClaimDisposition::Acquired(job) => {
            let manifest_bytes = job.manifest.to_json_bytes().unwrap_or_default();
            let manifest_val: Value =
                serde_json::from_slice(&manifest_bytes).unwrap_or(Value::Null);
            json!({
                "kind": "drive_packet_claimed",
                "request_id": request_id,
                "disposition": "acquired",
                "correlation_id": job.correlation_id.to_string(),
                "lease_token": job.lease_token.to_string(),
                "lease_expires_at_ms": job.lease_expires_at_ms,
                "version": job.version,
                "last_seq": job.last_seq,
                "current_stage": job.current_stage,
                "manifest_sha256": job.manifest_sha256,
                "manifest": manifest_val,
            })
        }
        DrivePacketClaimDisposition::AlreadyTerminal {
            correlation_id,
            status,
        } => json!({
            "kind": "drive_packet_claimed",
            "request_id": request_id,
            "disposition": "already_terminal",
            "correlation_id": correlation_id.to_string(),
            "status": status,
        }),
        DrivePacketClaimDisposition::ActiveElsewhere { correlation_id } => json!({
            "kind": "drive_packet_claimed",
            "request_id": request_id,
            "disposition": "active_elsewhere",
            "correlation_id": correlation_id.to_string(),
        }),
        DrivePacketClaimDisposition::Empty => json!({
            "kind": "drive_packet_claimed",
            "request_id": request_id,
            "disposition": "empty",
        }),
    };
    (200, json!({ "protocol_version": 1, "event": event }))
}

pub(crate) fn settled_response(settled: &DrivePacketSettled) -> (u16, Value) {
    (
        200,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "drive_packet_settled",
                "request_id": settled.request_id,
                "correlation_id": settled.correlation_id.to_string(),
                "sub_event_id": settled.sub_event_id.to_string(),
                "project_alias": settled.project_alias,
                "final_stage": settled.final_stage,
                "status": settled.status,
                "sequence": settled.sequence,
                "result_revision": settled.result_revision,
                "receipt_sha256": settled.receipt_sha256,
                "main_updated": settled.main_updated,
                "workspace_wake_enqueued": settled.workspace_wake_enqueued,
                "replayed": settled.replayed,
            }
        }),
    )
}

/// Decode a `200 OK` `drive_packet_claimed` response envelope on the Mac mini client.
pub fn decode_claim_response(
    body: &Value,
) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
    let ev = event_object(body, "drive_packet_claimed")?;
    match req_str(ev, "disposition")?.as_str() {
        "acquired" => {
            let manifest_val = ev
                .get("manifest")
                .ok_or_else(|| DrivePacketError::invalid("missing claimed manifest"))?;
            let manifest = DrivePacketManifest::from_json_value(manifest_val)?;
            Ok(DrivePacketClaimDisposition::Acquired(Box::new(
                DrivePacketClaimedJob {
                    correlation_id: req_uuid(ev, "correlation_id")?,
                    lease_token: req_uuid(ev, "lease_token")?,
                    lease_expires_at_ms: req_i64(ev, "lease_expires_at_ms")?,
                    version: req_i64(ev, "version")?,
                    last_seq: req_i64(ev, "last_seq")?,
                    current_stage: req_str(ev, "current_stage")?,
                    manifest_sha256: req_str(ev, "manifest_sha256")?,
                    manifest,
                },
            )))
        }
        "already_terminal" => Ok(DrivePacketClaimDisposition::AlreadyTerminal {
            correlation_id: req_uuid(ev, "correlation_id")?,
            status: req_str(ev, "status")?,
        }),
        "active_elsewhere" => Ok(DrivePacketClaimDisposition::ActiveElsewhere {
            correlation_id: req_uuid(ev, "correlation_id")?,
        }),
        "empty" => Ok(DrivePacketClaimDisposition::Empty),
        other => Err(DrivePacketError::invalid(format!(
            "unknown claim disposition `{other}`"
        ))),
    }
}

/// Decode a `200 OK` `drive_packet_settled` response envelope on the Mac mini client.
pub fn decode_settled_response(body: &Value) -> Result<DrivePacketSettled, DrivePacketError> {
    let ev = event_object(body, "drive_packet_settled")?;
    let status = match req_str(ev, "status")?.as_str() {
        "succeeded" => "succeeded",
        "failed" => "failed",
        other => {
            return Err(DrivePacketError::invalid(format!(
                "unknown settled status `{other}`"
            )))
        }
    };
    Ok(DrivePacketSettled {
        request_id: req_str(ev, "request_id")?,
        correlation_id: req_uuid(ev, "correlation_id")?,
        sub_event_id: req_uuid(ev, "sub_event_id")?,
        project_alias: req_str(ev, "project_alias")?,
        final_stage: req_str(ev, "final_stage")?,
        status,
        sequence: req_u64(ev, "sequence")?,
        result_revision: opt_str(ev, "result_revision")?,
        receipt_sha256: req_str(ev, "receipt_sha256")?,
        main_updated: req_bool(ev, "main_updated")?,
        workspace_wake_enqueued: req_bool(ev, "workspace_wake_enqueued")?,
        replayed: req_bool(ev, "replayed")?,
    })
}

fn event_object<'a>(
    body: &'a Value,
    expected_kind: &str,
) -> Result<&'a Map<String, Value>, DrivePacketError> {
    let top = body
        .as_object()
        .ok_or_else(|| DrivePacketError::invalid("response must be a JSON object"))?;
    if top.get("protocol_version").and_then(Value::as_u64) != Some(1) {
        return Err(DrivePacketError::invalid("unsupported protocol_version"));
    }
    let ev = top
        .get("event")
        .and_then(Value::as_object)
        .ok_or_else(|| DrivePacketError::invalid("missing response event object"))?;
    if req_str(ev, "kind")? != expected_kind {
        return Err(DrivePacketError::invalid(format!(
            "expected response event kind `{expected_kind}`"
        )));
    }
    Ok(ev)
}

fn reject_unknown_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    ctx: &str,
) -> Result<(), DrivePacketError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(DrivePacketError::invalid(format!(
                "unknown field `{key}` in {ctx} request"
            )));
        }
    }
    Ok(())
}

fn decode_steps(obj: &Map<String, Value>) -> Result<Vec<DrivePacketStepLog>, DrivePacketError> {
    let items = obj
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| DrivePacketError::invalid("missing array field `steps`"))?;
    let mut steps = Vec::with_capacity(items.len());
    for item in items {
        let map = item
            .as_object()
            .ok_or_else(|| DrivePacketError::invalid("step entry must be an object"))?;
        reject_unknown_keys(map, &["step_name", "exit_code", "summary"], "step_log")?;
        let raw_code = req_i64(map, "exit_code")?;
        let exit_code = i32::try_from(raw_code)
            .map_err(|_| DrivePacketError::invalid("step exit_code out of i32 range"))?;
        steps.push(DrivePacketStepLog {
            step_name: req_str(map, "step_name")?,
            exit_code,
            summary: req_str(map, "summary")?,
        });
    }
    Ok(steps)
}

fn req_str(obj: &Map<String, Value>, key: &str) -> Result<String, DrivePacketError> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| DrivePacketError::invalid(format!("missing string field `{key}`")))
}

fn opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, DrivePacketError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(DrivePacketError::invalid(format!(
            "optional field `{key}` must be a string or null"
        ))),
    }
}

fn req_uuid(obj: &Map<String, Value>, key: &str) -> Result<Uuid, DrivePacketError> {
    let raw = req_str(obj, key)?;
    Uuid::parse_str(&raw)
        .map_err(|_| DrivePacketError::invalid(format!("field `{key}` must be a valid UUID")))
}

fn opt_uuid(obj: &Map<String, Value>, key: &str) -> Result<Option<Uuid>, DrivePacketError> {
    match opt_str(obj, key)? {
        Some(raw) => Uuid::parse_str(&raw)
            .map(Some)
            .map_err(|_| DrivePacketError::invalid(format!("field `{key}` must be a valid UUID"))),
        None => Ok(None),
    }
}

fn req_u64(obj: &Map<String, Value>, key: &str) -> Result<u64, DrivePacketError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| DrivePacketError::invalid(format!("missing u64 field `{key}`")))
}

fn req_i64(obj: &Map<String, Value>, key: &str) -> Result<i64, DrivePacketError> {
    obj.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| DrivePacketError::invalid(format!("missing i64 field `{key}`")))
}

fn req_bool(obj: &Map<String, Value>, key: &str) -> Result<bool, DrivePacketError> {
    obj.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| DrivePacketError::invalid(format!("missing boolean field `{key}`")))
}
