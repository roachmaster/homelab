//! Scoped grant verification, subject-namespaced idempotency hashing, and runner
//! `/forge/v1/dispatch` projection for `forge_drive_packet_notify`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::auth::Principal;
use crate::db::task_submit::{
    identifier, valid_endpoint, RunnerSubmitClient, SubmitClient, SubmitRequest,
    SubmitTransportError,
};
use crate::{
    DrivePacketKind, DrivePacketNotify, McRequest, DRIVE_PACKET_NOTIFY_DESTINATION,
    DRIVE_PACKET_NOTIFY_TOOL,
};

const MAX_DISPATCH_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    dispatch_url: String,
    credential_file: PathBuf,
    grants: Vec<Grant>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    subject: String,
    project_alias: String,
    allowed_kinds: Vec<DrivePacketKind>,
}

impl Config {
    /// Validate canonical private `/forge/v1/dispatch` endpoint and explicit
    /// `(subject, project_alias, allowed_kinds)` grants before assembling gateway state.
    pub fn load(value: &Value) -> Result<Self, &'static str> {
        let config: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid drive_packet_notify configuration")?;
        if !valid_endpoint(&config.dispatch_url, &config.credential_file, false)
            || config.grants.is_empty()
        {
            return Err(
                concat!(
                    "drive_packet_notify requires a canonical private runner dispatch URL, ",
                    "absolute credential file and grants"
                ),
            );
        }
        for grant in &config.grants {
            if !crate::db::postgres_admin::valid_grant_subject(&grant.subject)
                || !identifier(&grant.project_alias)
                || grant.allowed_kinds.is_empty()
            {
                return Err("invalid drive_packet_notify grant");
            }
            let unique: BTreeSet<DrivePacketKind> = grant.allowed_kinds.iter().copied().collect();
            if unique.len() != grant.allowed_kinds.len() {
                return Err("duplicate packet_kind in drive_packet_notify grant");
            }
        }
        Ok(config)
    }
}

pub(crate) fn tool_json() -> Value {
    let mut schema = DrivePacketNotify::input_schema();
    schema["properties"]["view"] = crate::db::app::view_property();
    json!({
        "name": DRIVE_PACKET_NOTIFY_TOOL,
        "title": "Notify Mission Control of a staged Google Drive packet",
        "description": concat!(
            "Record a staged Google Drive packet (plan, candidate_test, or pull_request) ",
            "in forge_kernel and enqueue a Mac mini ingestion wakeup. ",
            "Reuse the same idempotency_key on retry."
        ),
        "inputSchema": schema,
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

#[derive(Deserialize)]
struct Receipt {
    protocol_version: u16,
    event: NotifiedEvent,
}

#[derive(Deserialize)]
struct NotifiedEvent {
    kind: String,
    request_id: String,
    correlation_id: String,
    sub_event_id: String,
    project_alias: String,
    packet_kind: String,
    current_stage: String,
    assigned_queue: String,
    manifest_sha256: String,
    status: String,
    sequence: u64,
}

pub(crate) struct Notifier {
    config: Config,
    client: Arc<SubmitClient>,
}

impl Notifier {
    pub(crate) fn new(config: Config) -> Self {
        let client = Arc::new(RunnerSubmitClient::new(
            &config.dispatch_url,
            &config.credential_file,
        ));
        Self { config, client }
    }

    pub(crate) fn bind(&mut self, client: Arc<SubmitClient>) {
        self.client = client;
    }

    pub(crate) fn discoverable(&self, principal: &Principal) -> bool {
        principal.has_scope("read")
            && self
                .config
                .grants
                .iter()
                .any(|grant| principal.subject.as_ref() == Some(&grant.subject))
    }

    pub(crate) fn notify(&self, principal: &Principal, args: &Value) -> Result<Value, String> {
        if !self.discoverable(principal) {
            return Err("drive packet notification is not granted".into());
        }
        let McRequest::DrivePacketNotify(mut packet) =
            crate::parse_tool_call(DRIVE_PACKET_NOTIFY_TOOL, args)
                .map_err(|e| format!("invalid drive_packet_notify arguments: {}", e.message()))?
        else {
            unreachable!()
        };
        let subject = principal
            .subject
            .as_deref()
            .ok_or("drive packet notification is not granted")?;
        if !self.config.grants.iter().any(|grant| {
            grant.subject == subject
                && grant.project_alias == packet.project_alias
                && grant.allowed_kinds.contains(&packet.packet_kind)
        }) {
            return Err(
                "drive packet notification is not granted on this project and packet_kind".into(),
            );
        }

        // Namespace caller idempotency_key by authenticated subject so distinct principals
        // never collide while retries survive token rotation.
        let material = json!(["mcp-drive-packet-v1", subject, packet.idempotency_key]).to_string();
        packet.idempotency_key = crate::db::util::sha256_hex(material.as_bytes());
        let request_id = uuid::Uuid::new_v4().to_string();
        let body = packet.dispatch_body(&request_id).to_string();
        if body.len() > MAX_DISPATCH_BYTES {
            return Err("drive packet notification exceeds the runner request size".into());
        }

        const UNCERTAIN: &str = "runner receipt unavailable. Retry with the same idempotency_key";
        let response = self
            .client
            .execute(SubmitRequest {
                destination: DRIVE_PACKET_NOTIFY_DESTINATION,
                request_id: request_id.clone(),
                body: body.into_bytes(),
            })
            .map_err(|error| match error {
                SubmitTransportError::Credential => {
                    "drive packet notification credential is unavailable"
                }
                SubmitTransportError::Unavailable => UNCERTAIN,
            })?;
        match response.status {
            202 => {}
            400 => return Err("runner rejected the drive packet notification fields".into()),
            401 | 403 => return Err("runner denied this drive packet notification".into()),
            409 => {
                return Err(
                    concat!(
                        "drive packet notification conflicts with an existing manifest ",
                        "for this idempotency_key"
                    )
                        .into(),
                )
            }
            _ => return Err(UNCERTAIN.into()),
        }
        if response.body.len() > MAX_DISPATCH_BYTES {
            return Err(UNCERTAIN.into());
        }
        let receipt: Receipt = serde_json::from_slice(&response.body).map_err(|_| UNCERTAIN)?;
        let ev = receipt.event;
        let expected_stage = format!("drive.{}", packet.packet_kind.as_str());
        if receipt.protocol_version != 1
            || ev.kind != "drive_packet_notified"
            || ev.request_id != request_id
            || ev.project_alias != packet.project_alias
            || ev.packet_kind != packet.packet_kind.as_str()
            || ev.current_stage != expected_stage
            || ev.assigned_queue != "mac.drive.ingest"
            || ev.status != "queued"
            || ev.sequence != 1
            || uuid::Uuid::parse_str(&ev.correlation_id).is_err()
            || uuid::Uuid::parse_str(&ev.sub_event_id).is_err()
            || ev.manifest_sha256.len() != 64
            || !ev.manifest_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(UNCERTAIN.into());
        }
        eprintln!(
            "drive_packet_notify subject={subject} request_id={request_id} correlation_id={}",
            ev.correlation_id
        );
        Ok(json!({
            "correlation_id": ev.correlation_id,
            "sub_event_id": ev.sub_event_id,
            "project_alias": ev.project_alias,
            "packet_kind": ev.packet_kind,
            "current_stage": ev.current_stage,
            "assigned_queue": ev.assigned_queue,
            "manifest_sha256": ev.manifest_sha256,
            "status": "queued",
            "sequence": 1,
        }))
    }
}
