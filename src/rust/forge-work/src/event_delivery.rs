//! Transport-independent contract for publishing committed Forge events.

pub mod consumer;
pub mod delivery_advice;
pub mod max_delivery;
mod retry;

pub use retry::RelayRetry;

#[cfg(test)]
mod tests;

use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt;
use uuid::Uuid;

pub const DELIVERY_SCHEMA_VERSION: u16 = 1;
pub const TASK_STREAM: &str = "FORGE_TASKS";
pub const WORKSPACE_STREAM: &str = "FORGE_WORKSPACES";
pub const WORKSPACE_SUBJECT: &str = "forge.workspaces.wake";
pub const RELEASE_STREAM: &str = "FORGE_RELEASES";
pub const TASK_SUBJECT_PREFIX: &str = "forge.tasks.dispatch";
pub const RELEASE_SUBJECT: &str = "forge.releases.ready";
pub const MAX_BATCH: usize = 256;
const MAX_PAYLOAD_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryEvent {
    pub schema_version: u16,
    pub event_id: Uuid,
    pub kind: DeliveryKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryKind {
    TaskDispatch { task_id: Uuid, profile: String },
    ReleaseReady { version: String, roles: Vec<String> },
    WorkspaceWake { project: String },
}

impl DeliveryEvent {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        if self.schema_version != DELIVERY_SCHEMA_VERSION || self.event_id.is_nil() {
            return Err(DeliveryError::InvalidEvent(
                "invalid version or event identity",
            ));
        }
        match &self.kind {
            DeliveryKind::TaskDispatch { task_id, profile } => {
                if task_id.is_nil() || !identifier(profile, 64) {
                    return Err(DeliveryError::InvalidEvent("invalid task or profile"));
                }
            }
            DeliveryKind::WorkspaceWake { project } => {
                if !identifier(project, 64) {
                    return Err(DeliveryError::InvalidEvent("invalid workspace project"));
                }
            }
            DeliveryKind::ReleaseReady { version, roles } => {
                if !identifier(version, 128) || roles.is_empty() || roles.len() > 64 {
                    return Err(DeliveryError::InvalidEvent("invalid release or role count"));
                }
                let mut seen = BTreeSet::new();
                if roles
                    .iter()
                    .any(|role| !identifier(role, 64) || !seen.insert(role))
                {
                    return Err(DeliveryError::InvalidEvent(
                        "invalid or duplicate release role",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn subject(&self) -> String {
        match &self.kind {
            DeliveryKind::TaskDispatch { profile, .. } => {
                format!("{TASK_SUBJECT_PREFIX}.{profile}")
            }
            DeliveryKind::ReleaseReady { .. } => RELEASE_SUBJECT.into(),
            DeliveryKind::WorkspaceWake { .. } => WORKSPACE_SUBJECT.into(),
        }
    }

    pub fn stream(&self) -> &'static str {
        match self.kind {
            DeliveryKind::TaskDispatch { .. } => TASK_STREAM,
            DeliveryKind::ReleaseReady { .. } => RELEASE_STREAM,
            DeliveryKind::WorkspaceWake { .. } => WORKSPACE_STREAM,
        }
    }

    pub fn to_payload(&self) -> Result<Vec<u8>, DeliveryError> {
        self.validate()?;
        let id = self.event_id.to_string();
        let schema_version = self.schema_version;
        let payload = match &self.kind {
            DeliveryKind::TaskDispatch { task_id, profile } => json!({
                "schema_version": schema_version,
                "event_id": id,
                "kind": "task_dispatch",
                "task_id": task_id.to_string(),
                "profile": profile,
            }),
            DeliveryKind::WorkspaceWake { project } => {
                json!({"schema_version":schema_version,"kind":"workspace_wake","event_id":id,"project":project})
            }
            DeliveryKind::ReleaseReady { version, roles } => json!({
                "schema_version": schema_version,
                "event_id": id,
                "kind": "release_ready",
                "version": version,
                "roles": roles,
            }),
        };
        serde_json::to_vec(&payload)
            .map_err(|_| DeliveryError::InvalidEvent("cannot encode event payload"))
    }

    pub fn from_payload(payload: &[u8]) -> Result<Self, DeliveryError> {
        let invalid = DeliveryError::InvalidEvent("invalid event payload");
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(invalid);
        }
        let text = std::str::from_utf8(payload).map_err(|_| invalid.clone())?;
        let event = crate::strict_json::parse_strict(text).map_err(|_| invalid.clone())?;
        let fields = if event["kind"] == "workspace_wake" {
            4
        } else {
            5
        };
        if event.as_object().map(serde_json::Map::len) != Some(fields) {
            return Err(invalid);
        }
        let schema_version = event["schema_version"]
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| invalid.clone())?;
        let event_id = parse_id(&event["event_id"]).ok_or_else(|| invalid.clone())?;
        let kind = match event["kind"].as_str() {
            Some("task_dispatch") => DeliveryKind::TaskDispatch {
                task_id: parse_id(&event["task_id"]).ok_or_else(|| invalid.clone())?,
                profile: event["profile"].as_str().ok_or(invalid)?.to_owned(),
            },
            Some("workspace_wake") => DeliveryKind::WorkspaceWake {
                project: event["project"].as_str().ok_or(invalid)?.to_owned(),
            },
            Some("release_ready") => DeliveryKind::ReleaseReady {
                version: event["version"]
                    .as_str()
                    .ok_or_else(|| invalid.clone())?
                    .to_owned(),
                roles: event["roles"]
                    .as_array()
                    .and_then(|roles| {
                        roles
                            .iter()
                            .map(|role| role.as_str().map(str::to_owned))
                            .collect()
                    })
                    .ok_or(invalid)?,
            },
            _ => return Err(invalid),
        };
        let event = Self {
            schema_version,
            event_id,
            kind,
        };
        event.validate()?;
        Ok(event)
    }
}

fn identifier(value: &str, max_len: usize) -> bool {
    value.len() <= max_len
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

fn parse_id(value: &Value) -> Option<Uuid> {
    let text = value.as_str()?;
    let result = Uuid::parse_str(text).ok()?;
    (result.to_string() == text).then_some(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishReceipt {
    pub stream: String,
    pub sequence: u64,
}

/// The store selects committed events still awaiting confirmation. Confirmation
/// applies to one event ID and must be idempotent if the caller retries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxRequest {
    PruneConfirmed {
        limit: usize,
    },
    Pending {
        limit: usize,
    },
    Confirm {
        event_id: Uuid,
        receipt: PublishReceipt,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxResponse {
    Pruned(usize),
    Pending(Vec<DeliveryEvent>),
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    InvalidEvent(&'static str),
    Contract(&'static str),
    Unavailable(String),
    Store(String),
    Publisher(String),
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEvent(reason) => write!(f, "invalid delivery event: {reason}"),
            Self::Contract(reason) => write!(f, "delivery port contract: {reason}"),
            Self::Unavailable(reason) => write!(f, "delivery store unavailable: {reason}"),
            Self::Store(reason) => write!(f, "delivery store: {reason}"),
            Self::Publisher(reason) => write!(f, "delivery publisher: {reason}"),
        }
    }
}

impl std::error::Error for DeliveryError {}

pub struct OutboxRelay<S, P> {
    store: S,
    publisher: P,
}

impl<S, P> OutboxRelay<S, P>
where
    S: IoClient<Request = OutboxRequest, Response = OutboxResponse, Error = DeliveryError>,
    P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
{
    pub fn new(store: S, publisher: P) -> Self {
        Self { store, publisher }
    }

    /// Run one bounded maintenance batch on the same owner-scoped store. No broker
    /// operation is involved and the store may retain unresolved notifications.
    pub fn prune_confirmed(&self, limit: usize) -> Result<usize, DeliveryError> {
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(DeliveryError::Contract("invalid retention batch size"));
        }
        match self
            .store
            .execute(OutboxRequest::PruneConfirmed { limit })?
        {
            OutboxResponse::Pruned(count) if count <= limit => Ok(count),
            _ => Err(DeliveryError::Contract("unexpected retention receipt")),
        }
    }

    /// Returns the number of confirmed publications in a successful turn.
    /// A publish failure defers that stream's remaining events. Independent
    /// streams can advance before the first publish error is returned. The
    /// host schedules retry using the same stored event identities.
    pub fn run_once(&self, limit: usize) -> Result<usize, DeliveryError> {
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(DeliveryError::Contract("invalid outbox batch size"));
        }
        let OutboxResponse::Pending(events) =
            self.store.execute(OutboxRequest::Pending { limit })?
        else {
            return Err(DeliveryError::Contract("expected a pending batch"));
        };
        if events.len() > limit {
            return Err(DeliveryError::Contract(
                "store exceeded the outbox batch size",
            ));
        }
        let mut seen = BTreeSet::new();
        for event in &events {
            event.validate()?;
            if !seen.insert(event.event_id) {
                return Err(DeliveryError::Contract(
                    "store returned duplicate event identities",
                ));
            }
        }
        let count = events.len();
        let mut blocked_streams = BTreeSet::new();
        let mut first_publish_error = None;
        for event in events {
            let event_id = event.event_id;
            let expected_stream = event.stream();
            if blocked_streams.contains(expected_stream) {
                continue;
            }
            let receipt = match self.publisher.execute(event) {
                Ok(receipt) => receipt,
                Err(error @ DeliveryError::Publisher(_)) => {
                    blocked_streams.insert(expected_stream);
                    first_publish_error.get_or_insert(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if receipt.stream != expected_stream || receipt.sequence == 0 {
                return Err(DeliveryError::Contract("invalid publish acknowledgment"));
            }
            let confirmation = self
                .store
                .execute(OutboxRequest::Confirm { event_id, receipt })?;
            if confirmation != OutboxResponse::Confirmed {
                return Err(DeliveryError::Contract("expected event confirmation"));
            }
        }
        first_publish_error.map_or(Ok(count), Err)
    }
}
