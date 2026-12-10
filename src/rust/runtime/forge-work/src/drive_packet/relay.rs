//! `OutboxRequest` `IoClient` adapter bridging `forge_kernel.outbox` (`KernelStoreRequest`)
//! into `OutboxRelay` for NATS JetStream publication and confirmation pruning.

use crate::event_delivery::{
    DeliveryError, DeliveryEvent, OutboxRequest, OutboxResponse, MAX_BATCH,
};
use crate::kernel::{KernelError, KernelStoreRequest, KernelStoreResponse, OutboxRecord};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const DEFAULT_RESERVATION_TTL_SECS: u64 = 30;

#[derive(Clone, Debug)]
struct ReservationEntry {
    outbox_seq: i64,
    stream_name: String,
}

/// Adapts any `KernelStoreRequest` `IoClient` (`PgKernelStore` or `MemoryKernelStore`) to the
/// `OutboxRequest` port consumed by `OutboxRelay`.
pub struct KernelOutboxAdapter<S> {
    store: S,
    relay_session: Uuid,
    lease_ttl_secs: u64,
    clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    reservations: Mutex<BTreeMap<Uuid, ReservationEntry>>,
}

impl<S> KernelOutboxAdapter<S> {
    pub fn new(store: S) -> Self {
        Self::with_options(
            store,
            Uuid::new_v4(),
            DEFAULT_RESERVATION_TTL_SECS,
            Arc::new(system_unix_ms),
        )
    }

    pub fn with_options(
        store: S,
        relay_session: Uuid,
        lease_ttl_secs: u64,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self {
            store,
            relay_session,
            lease_ttl_secs: lease_ttl_secs.max(5),
            clock_ms,
            reservations: Mutex::new(BTreeMap::new()),
        }
    }

    pub const fn relay_session(&self) -> Uuid {
        self.relay_session
    }

    pub fn store(&self) -> &S {
        &self.store
    }
}

impl<S> IoClient for KernelOutboxAdapter<S>
where
    S: IoClient<
        Request = KernelStoreRequest,
        Response = KernelStoreResponse,
        Error = KernelError,
    >,
{
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            OutboxRequest::Pending { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid kernel outbox batch size".into()));
                }
                let response = self
                    .store
                    .execute(KernelStoreRequest::ReserveOutbox {
                        relay_session: self.relay_session,
                        limit,
                        lease_ttl_secs: self.lease_ttl_secs,
                        now_unix_ms: (self.clock_ms)(),
                    })
                    .map_err(map_store_error)?;
                let KernelStoreResponse::OutboxReserved(rows) = response else {
                    return Err(DeliveryError::Contract(
                        "unexpected kernel outbox reservation response",
                    ));
                };
                let mut guard = self
                    .reservations
                    .lock()
                    .map_err(|_| DeliveryError::Store("kernel outbox lock poisoned".into()))?;
                let mut events = Vec::with_capacity(rows.len());
                for row in rows {
                    let event = decode_outbox_row(&row)?;
                    guard.insert(
                        row.sub_event_id,
                        ReservationEntry {
                            outbox_seq: row.outbox_seq,
                            stream_name: row.stream_name,
                        },
                    );
                    events.push(event);
                }
                Ok(OutboxResponse::Pending(events))
            }
            OutboxRequest::Confirm { event_id, receipt } => {
                if receipt.sequence == 0 {
                    return Err(DeliveryError::Store(
                        "publication sequence must be positive".into(),
                    ));
                }
                let entry = {
                    let guard = self
                        .reservations
                        .lock()
                        .map_err(|_| DeliveryError::Store("kernel outbox lock poisoned".into()))?;
                    guard.get(&event_id).cloned()
                }
                .ok_or_else(|| {
                    DeliveryError::Store(
                        "publication receipt did not match a reserved kernel event".into(),
                    )
                })?;
                if receipt.stream != entry.stream_name {
                    return Err(DeliveryError::Store(
                        "publication stream disagreed with reserved kernel outbox row".into(),
                    ));
                }
                let response = self
                    .store
                    .execute(KernelStoreRequest::ConfirmOutbox {
                        relay_session: self.relay_session,
                        outbox_seqs: vec![entry.outbox_seq],
                        now_unix_ms: (self.clock_ms)(),
                    })
                    .map_err(map_store_error)?;
                let KernelStoreResponse::OutboxConfirmed { confirmed_count } = response else {
                    return Err(DeliveryError::Contract(
                        "unexpected kernel outbox confirmation response",
                    ));
                };
                if confirmed_count != 1 {
                    return Err(DeliveryError::Store(
                        "publication receipt did not match an unconfirmed kernel reservation"
                            .into(),
                    ));
                }
                if let Ok(mut guard) = self.reservations.lock() {
                    guard.remove(&event_id);
                }
                Ok(OutboxResponse::Confirmed)
            }
            OutboxRequest::PruneConfirmed { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store(
                        "invalid kernel retention batch size".into(),
                    ));
                }
                let response = self
                    .store
                    .execute(KernelStoreRequest::PruneOutbox { limit })
                    .map_err(map_store_error)?;
                match response {
                    KernelStoreResponse::OutboxPruned { pruned_count } if pruned_count <= limit => {
                        Ok(OutboxResponse::Pruned(pruned_count))
                    }
                    _ => Err(DeliveryError::Contract(
                        "invalid kernel database retention count",
                    )),
                }
            }
        }
    }
}

fn decode_outbox_row(row: &OutboxRecord) -> Result<DeliveryEvent, DeliveryError> {
    let raw = serde_json::to_vec(&row.payload)
        .map_err(|_| DeliveryError::Store("cannot serialize kernel outbox payload".into()))?;
    let event = DeliveryEvent::from_payload(&raw)?;
    if event.event_id != row.sub_event_id
        || event.stream() != row.stream_name
        || event.subject() != row.subject
    {
        return Err(DeliveryError::Store(
            "kernel outbox row envelope disagreed with DeliveryEvent payload".into(),
        ));
    }
    Ok(event)
}

fn map_store_error(error: KernelError) -> DeliveryError {
    DeliveryError::Store(error.to_string())
}

fn system_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
