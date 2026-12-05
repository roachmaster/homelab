//! Record a broker max-delivery advisory before confirming it to JetStream.
//! Task execution and its PostgreSQL retry budget remain with the task owner.

use super::{DeliveryError, TASK_STREAM};
use forge_core::io_client::IoClient;
use uuid::Uuid;

const SUBJECT: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaxDelivery {
    pub advisory_id: String,
    pub pool: String,
    pub sequence: i64,
    pub deliveries: i64,
}

impl MaxDelivery {
    /// The subject is broker-generated; require its pool and stream in the payload too.
    pub fn decode(subject: &str, payload: &[u8]) -> Result<Self, DeliveryError> {
        let invalid = DeliveryError::InvalidEvent("invalid task max-delivery advisory");
        if payload.len() > 8192 {
            return Err(invalid);
        }
        let pool = subject.strip_prefix(SUBJECT).ok_or(invalid.clone())?;
        if pool.is_empty()
            || pool.len() > 63
            || !pool
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid);
        }
        let text = std::str::from_utf8(payload).map_err(|_| invalid.clone())?;
        let value = crate::strict_json::parse_strict(text).map_err(|_| invalid.clone())?;
        if value["type"] != "io.nats.jetstream.advisory.v1.max_deliver"
            || value["stream"] != TASK_STREAM
            || value["consumer"] != pool
        {
            return Err(invalid);
        }
        let id = value["id"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .ok_or(invalid.clone())?;
        let positive = |key: &str| {
            value[key]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or(invalid.clone())
        };
        Ok(Self {
            advisory_id: id.into(),
            pool: pool.into(),
            sequence: positive("stream_seq")?,
            deliveries: positive("deliveries")?,
        })
    }
}

/// The original message may already be removed. Its broker message ID can identify a
/// corrupt body; the database independently verifies the event belongs to this pool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryDiagnostic {
    pub advisory: MaxDelivery,
    pub event: Option<Uuid>,
}

/// The relay calls this boundary for messages pulled from its protected advisory durable.
/// Loss of either dependency keeps the broker delivery eligible for replay.
pub fn record_before_ack(
    subject: &str,
    payload: &[u8],
    original: impl FnOnce(&MaxDelivery) -> Result<Option<String>, DeliveryError>,
    store: &impl IoClient<Request = DeliveryDiagnostic, Response = (), Error = DeliveryError>,
    ack: impl FnOnce() -> Result<(), DeliveryError>,
) -> Result<(), DeliveryError> {
    let advisory = MaxDelivery::decode(subject, payload)?;
    let event = original(&advisory)?
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .filter(|id| !id.is_nil());
    store.execute(DeliveryDiagnostic { advisory, event })?;
    ack()
}

#[cfg(test)]
mod tests;
