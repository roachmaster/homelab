//! Transport-neutral adapter bridging `KernelStoreRequest` outbox rows onto `OutboxRelay`.

use super::port::{KernelStoreRequest, KernelStoreResponse};
use super::types::{KernelError, OutboxRecord, OutboxWakeup};
use crate::event_delivery::{
    DeliveryError, DeliveryEvent, OutboxRequest, OutboxResponse, MAX_BATCH,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const DEFAULT_OUTBOX_LEASE_TTL_SECS: u64 = 30;

fn system_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn map_kernel_err(err: KernelError) -> DeliveryError {
    match err {
        KernelError::Validation(_) | KernelError::PayloadCodec(_) => {
            DeliveryError::InvalidEvent("invalid kernel outbox event")
        }
        other => DeliveryError::Store(other.to_string()),
    }
}

/// Validate that a kernel `OutboxWakeup` satisfies the `DeliveryEvent` contract
/// (`schema_version`, `event_id == sub_event_id`, `stream_name`, and `subject`)
/// before persisting it into `forge_kernel.outbox`.
pub fn validate_outbox_delivery(
    sub_event_id: Uuid,
    wakeup: &OutboxWakeup,
) -> Result<DeliveryEvent, KernelError> {
    wakeup.validate()?;
    let bytes = serde_json::to_vec(&wakeup.payload)
        .map_err(|e| KernelError::Validation(format!("cannot serialize outbox payload: {e}")))?;
    let event = DeliveryEvent::from_payload(&bytes)
        .map_err(|e| KernelError::Validation(format!("invalid outbox delivery event: {e}")))?;
    if event.event_id != sub_event_id {
        return Err(KernelError::Validation(
            "outbox payload event_id must match sub_event_id".into(),
        ));
    }
    if event.stream() != wakeup.stream_name || event.subject() != wakeup.subject {
        return Err(KernelError::Validation(
            "outbox stream_name or subject does not match DeliveryEvent routing".into(),
        ));
    }
    Ok(event)
}

fn decode_outbox_delivery(record: &OutboxRecord) -> Result<DeliveryEvent, DeliveryError> {
    let bytes = serde_json::to_vec(&record.payload)
        .map_err(|_| DeliveryError::InvalidEvent("cannot serialize outbox payload"))?;
    let event = DeliveryEvent::from_payload(&bytes)?;
    if event.event_id != record.sub_event_id {
        return Err(DeliveryError::InvalidEvent(
            "outbox event_id must match sub_event_id",
        ));
    }
    if event.stream() != record.stream_name || event.subject() != record.subject {
        return Err(DeliveryError::InvalidEvent(
            "outbox stream or subject mismatch",
        ));
    }
    Ok(event)
}

/// Adapts any `KernelStoreRequest` `IoClient` (`MemoryKernelStore` or `PgKernelStore`)
/// to `OutboxRelay`'s `OutboxRequest` / `OutboxResponse` contract.
pub struct KernelOutboxAdapter<S> {
    store: S,
    relay_session: Uuid,
    lease_ttl_secs: u64,
    clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    reserved_seqs: Mutex<BTreeMap<Uuid, i64>>,
}

impl<S> KernelOutboxAdapter<S> {
    pub fn new(store: S) -> Self {
        Self::with_session_and_clock(
            store,
            Uuid::new_v4(),
            DEFAULT_OUTBOX_LEASE_TTL_SECS,
            Arc::new(system_clock_ms),
        )
    }

    pub fn with_session_and_clock(
        store: S,
        relay_session: Uuid,
        lease_ttl_secs: u64,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            store,
            relay_session,
            lease_ttl_secs: lease_ttl_secs.clamp(5, 3600),
            clock_ms,
            reserved_seqs: Mutex::new(BTreeMap::new()),
        }
    }

    pub const fn relay_session(&self) -> Uuid {
        self.relay_session
    }

    pub fn inner(&self) -> &S {
        &self.store
    }
}

impl<S> IoClient for KernelOutboxAdapter<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>,
{
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        match request {
            OutboxRequest::Pending { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid relay batch size".into()));
                }
                let now_unix_ms = (self.clock_ms)();
                let resp = self
                    .store
                    .execute(KernelStoreRequest::ReserveOutbox {
                        relay_session: self.relay_session,
                        limit,
                        lease_ttl_secs: self.lease_ttl_secs,
                        now_unix_ms,
                    })
                    .map_err(map_kernel_err)?;
                let KernelStoreResponse::OutboxReserved(records) = resp else {
                    return Err(DeliveryError::Contract("expected OutboxReserved response"));
                };
                let mut map = self
                    .reserved_seqs
                    .lock()
                    .map_err(|_| DeliveryError::Store("kernel outbox lock poisoned".into()))?;
                map.clear();
                let mut events = Vec::with_capacity(records.len());
                for rec in &records {
                    let ev = decode_outbox_delivery(rec)?;
                    map.insert(rec.sub_event_id, rec.outbox_seq);
                    events.push(ev);
                }
                Ok(OutboxResponse::Pending(events))
            }
            OutboxRequest::Confirm { event_id, receipt } => {
                if receipt.sequence == 0 {
                    return Err(DeliveryError::Contract("invalid zero publish sequence"));
                }
                let outbox_seq = {
                    let mut map = self
                        .reserved_seqs
                        .lock()
                        .map_err(|_| DeliveryError::Store("kernel outbox lock poisoned".into()))?;
                    map.remove(&event_id).ok_or_else(|| {
                        DeliveryError::Store(
                            "publication receipt did not match a reserved kernel outbox row".into(),
                        )
                    })?
                };
                let now_unix_ms = (self.clock_ms)();
                let resp = self
                    .store
                    .execute(KernelStoreRequest::ConfirmOutbox {
                        relay_session: self.relay_session,
                        outbox_seqs: vec![outbox_seq],
                        now_unix_ms,
                    })
                    .map_err(map_kernel_err)?;
                match resp {
                    KernelStoreResponse::OutboxConfirmed { confirmed_count: 1 } => {
                        Ok(OutboxResponse::Confirmed)
                    }
                    KernelStoreResponse::OutboxConfirmed { .. } => Err(DeliveryError::Store(
                        "publication receipt did not match a reserved event".into(),
                    )),
                    _ => Err(DeliveryError::Contract("expected OutboxConfirmed response")),
                }
            }
            OutboxRequest::PruneConfirmed { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid retention batch size".into()));
                }
                let resp = self
                    .store
                    .execute(KernelStoreRequest::PruneOutbox { limit })
                    .map_err(map_kernel_err)?;
                match resp {
                    KernelStoreResponse::OutboxPruned { pruned_count } if pruned_count <= limit => {
                        Ok(OutboxResponse::Pruned(pruned_count))
                    }
                    _ => Err(DeliveryError::Contract("unexpected kernel prune receipt")),
                }
            }
        }
    }
}
