//! Edge codec and `/forge/v1/dispatch` header/variant projection for Drive packet routes.

use super::settlement_codec::{claimed_response, decode_claim, decode_settle, settled_response};
use super::settlement_types::{
    DrivePacketDispatchOutcome, DRIVE_PACKET_CLAIM_DESTINATION, DRIVE_PACKET_SETTLE_DESTINATION,
};
use super::types::{
    DrivePacketAccepted, DrivePacketCommand, DrivePacketError, DrivePacketKind,
    DrivePacketNotifyInput, DrivePacketRoute, DRIVE_PACKET_NOTIFY_DESTINATION,
};
use serde_json::{json, Map, Value};

const ALLOWED_NOTIFY_KEYS: [&str; 13] = [
    "kind",
    "request_id",
    "project_alias",
    "packet_kind",
    "drive_folder_path",
    "drive_folder_id",
    "patch_file_name",
    "bundle_file_name",
    "manifest_file_name",
    "packet_sha256",
    "base_revision",
    "target_branch",
    "summary",
];

const IDEMPOTENCY_KEY_FIELD: &str = "idempotency_key";

/// Return `true` when `Forge-Destination` selects any Drive packet capability route.
pub fn handles(destination: &str) -> bool {
    matches!(
        destination,
        DRIVE_PACKET_NOTIFY_DESTINATION
            | DRIVE_PACKET_CLAIM_DESTINATION
            | DRIVE_PACKET_SETTLE_DESTINATION
    )
}

/// Resolve a `Forge-Destination` header value into a typed `DrivePacketRoute`.
pub fn destination(destination: &str) -> Result<DrivePacketRoute, DrivePacketError> {
    match destination {
        DRIVE_PACKET_NOTIFY_DESTINATION => Ok(DrivePacketRoute::Notify),
        DRIVE_PACKET_CLAIM_DESTINATION => Ok(DrivePacketRoute::Claim),
        DRIVE_PACKET_SETTLE_DESTINATION => Ok(DrivePacketRoute::Settle),
        _ => Err(DrivePacketError::rejected(
            404,
            "not_found",
            "unknown drive packet destination",
        )),
    }
}

/// Decode a validated JSON object body against the registered `route` and `Forge-Request-Id`.
///
/// Header/variant agreement is enforced before any store call: `route` selects the expected
/// `"kind"` discriminator and `correlation` must match `"request_id"` verbatim.
pub fn decode(
    route: DrivePacketRoute,
    correlation: &str,
    body: &Value,
) -> Result<DrivePacketCommand, DrivePacketError> {
    let Some(obj) = body.as_object() else {
        return Err(DrivePacketError::invalid(
            "dispatch body must be a JSON object",
        ));
    };
    match route {
        DrivePacketRoute::Notify => {
            for key in obj.keys() {
                if key != IDEMPOTENCY_KEY_FIELD && !ALLOWED_NOTIFY_KEYS.contains(&key.as_str()) {
                    return Err(DrivePacketError::invalid(format!(
                        "unknown field `{key}` in drive_packet_notify request"
                    )));
                }
            }
            let kind = req_str(obj, "kind")?;
            if kind != "drive_packet_notify" {
                return Err(DrivePacketError::invalid(
                    "payload kind does not match Forge-Destination drive.packet.notify",
                ));
            }
            let body_request_id = req_str(obj, "request_id")?;
            if body_request_id != correlation {
                return Err(DrivePacketError::invalid(
                    "payload request_id must match Forge-Request-Id header",
                ));
            }
            let raw_packet_kind = req_str(obj, "packet_kind")?;
            let packet_kind =
                DrivePacketKind::parse(&raw_packet_kind).map_err(DrivePacketError::invalid)?;
            let input = DrivePacketNotifyInput {
                request_id: body_request_id,
                project_alias: req_str(obj, "project_alias")?,
                packet_kind,
                drive_folder_path: req_str(obj, "drive_folder_path")?,
                drive_folder_id: opt_str(obj, "drive_folder_id")?,
                patch_file_name: opt_str(obj, "patch_file_name")?,
                bundle_file_name: opt_str(obj, "bundle_file_name")?,
                manifest_file_name: opt_str(obj, "manifest_file_name")?,
                packet_sha256: req_str(obj, "packet_sha256")?,
                base_revision: opt_str(obj, "base_revision")?,
                target_branch: opt_str(obj, "target_branch")?,
                summary: req_str(obj, "summary")?,
                idempotency_key: req_str(obj, IDEMPOTENCY_KEY_FIELD)?,
            }
            .normalize_and_validate()?;
            Ok(DrivePacketCommand::Notify(input))
        }
        DrivePacketRoute::Claim => decode_claim(correlation, obj),
        DrivePacketRoute::Settle => decode_settle(correlation, obj),
    }
}

/// Render an accepted `DrivePacketAccepted` receipt as a `202 Accepted` dispatch envelope.
pub fn accepted_response(accepted: &DrivePacketAccepted) -> (u16, Value) {
    (
        202,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "drive_packet_notified",
                "request_id": accepted.request_id,
                "correlation_id": accepted.correlation_id.to_string(),
                "sub_event_id": accepted.sub_event_id.to_string(),
                "project_alias": accepted.project_alias,
                "packet_kind": accepted.packet_kind.as_str(),
                "current_stage": accepted.current_stage,
                "assigned_queue": accepted.assigned_queue,
                "manifest_sha256": accepted.manifest_sha256,
                "status": accepted.status,
                "sequence": accepted.sequence,
                "replayed": accepted.replayed,
            }
        }),
    )
}

/// Render any `DrivePacketDispatchOutcome` (`Notify`, `Claim`, or `Settle`) as `(status, body)`.
pub fn dispatch_response(outcome: &DrivePacketDispatchOutcome) -> (u16, Value) {
    match outcome {
        DrivePacketDispatchOutcome::Notified(accepted) => accepted_response(accepted),
        DrivePacketDispatchOutcome::Claimed {
            request_id,
            disposition,
        } => claimed_response(request_id, disposition),
        DrivePacketDispatchOutcome::Settled(settled) => settled_response(settled),
    }
}

/// Render a rejected or unavailable `DrivePacketError` in the runner dispatch failure shape.
pub fn failed(correlation: Option<&str>, error: &DrivePacketError) -> (u16, Value) {
    let (status, code, reason) = match error {
        DrivePacketError::Rejected {
            status,
            code,
            reason,
        } => (*status, *code, reason.as_str()),
        DrivePacketError::Unavailable(reason) => (503, "unavailable", reason.as_str()),
    };
    let Some(correlation) = correlation else {
        return (status, json!({ "error": code }));
    };
    (
        status,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "drive_packet_failed",
                "request_id": correlation,
                "code": code,
                "reason": reason,
            }
        }),
    )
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
