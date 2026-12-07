//! Scoped PostgreSQL implementation of the JetStream outbox port.

use crate::boot::DatabaseSessionFactory;
use crate::io_client::DatabaseRow;
use crate::{AdapterError, DatabaseSession, PgConfig};
use forge_core::{io_client::IoClient, provider::Factory};
use forge_work::event_delivery::max_delivery::DeliveryDiagnostic;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRequest, OutboxResponse,
    DELIVERY_SCHEMA_VERSION, MAX_BATCH,
};
use std::sync::Mutex;
use uuid::Uuid;

/// The session identity fences publication receipts across independent relays.
/// A reconnect keeps the identity so it can retry its own pending reservations.
pub struct PgOutbox {
    factory: DatabaseSessionFactory,
    session: Mutex<Option<DatabaseSession>>,
    relay_session: Uuid,
    workspace: bool,
}

impl PgOutbox {
    pub fn new(config: PgConfig) -> Self {
        Self::with_sessions(DatabaseSessionFactory::new(config))
    }

    pub fn with_sessions(factory: DatabaseSessionFactory) -> Self {
        Self {
            factory,
            session: Mutex::new(None),
            relay_session: Uuid::new_v4(),
            workspace: false,
        }
    }

    /// Select the independent merge-event queue on this owner-scoped session.
    pub fn workspace_wakeups(mut self) -> Self {
        self.workspace = true;
        self
    }

    fn with_session<T>(
        &self,
        operation: impl FnOnce(&mut DatabaseSession) -> Result<T, AdapterError>,
    ) -> Result<T, DeliveryError> {
        let mut slot = self
            .session
            .lock()
            .map_err(|_| DeliveryError::Store("relay database session lock poisoned".into()))?;
        if slot.is_none() {
            *slot = Some(self.factory.create().map_err(store_error)?);
        }
        let result = operation(slot.as_mut().expect("session was connected"));
        if result.is_err() {
            // A closed or interrupted connection must not survive the next tick.
            *slot = None;
        }
        result.map_err(store_error)
    }
}

impl IoClient for PgOutbox {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        match request {
            OutboxRequest::PruneConfirmed { .. } if self.workspace => {
                Err(DeliveryError::Contract("workspace history is retained"))
            }
            OutboxRequest::PruneConfirmed { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid retention batch size".into()));
                }
                let count = self.with_session(|db| {
                    db.call_scalar::<i32>(
                        "SELECT forge_event_relay_api.prune_confirmed($1)",
                        &[&(limit as i32)],
                    )
                })?;
                count
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n <= limit)
                    .map(OutboxResponse::Pruned)
                    .ok_or(DeliveryError::Contract("invalid database retention count"))
            }

            OutboxRequest::Pending { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid relay batch size".into()));
                }
                let limit = limit as i32;
                if self.workspace {
                    let rows = self.with_session(|db| {
                        db.query_rows(
                            "SELECT * FROM forge_event_relay_api.pending_workspace($1,$2)",
                            &[&self.relay_session, &limit],
                        )
                    })?;
                    let events = rows
                        .iter()
                        .map(decode_workspace)
                        .collect::<Result<_, _>>()?;
                    return Ok(OutboxResponse::Pending(events));
                }
                let rows = self.with_session(|db| {
                    db.query_rows(
                        "SELECT * FROM forge_event_relay_api.pending($1,$2)",
                        &[&self.relay_session, &limit],
                    )
                })?;
                rows.iter()
                    .map(decode_pending)
                    .collect::<Result<Vec<_>, _>>()
                    .map(OutboxResponse::Pending)
            }
            OutboxRequest::Confirm { event_id, receipt } => {
                let sequence = i64::try_from(receipt.sequence).map_err(|_| {
                    DeliveryError::Store("publication sequence is out of range".into())
                })?;
                let accepted = self.with_session(|db| {
                    db.call_bool(
                        if self.workspace {
                            "SELECT forge_event_relay_api.confirm_workspace($1,$2,$3,$4)"
                        } else {
                            "SELECT forge_event_relay_api.confirm($1,$2,$3,$4)"
                        },
                        &[&self.relay_session, &event_id, &receipt.stream, &sequence],
                    )
                })?;
                if !accepted {
                    return Err(DeliveryError::Store(
                        "publication receipt did not match a reserved event".into(),
                    ));
                }
                Ok(OutboxResponse::Confirmed)
            }
        }
    }
}

pub struct PgDeliveryAlerts(pub PgOutbox);

impl PgDeliveryAlerts {
    /// The installed relay must be able to enroll and record before reporting ready.
    pub fn check_ready(&self) -> Result<(), DeliveryError> {
        if self.0.with_session(|db| {
            db.call_bool("SELECT forge_event_relay_api.delivery_alerts_ready()", &[])
        })? {
            Ok(())
        } else {
            Err(DeliveryError::Store(
                "max-delivery storage unavailable".into(),
            ))
        }
    }
}

impl IoClient for PgDeliveryAlerts {
    type Request = DeliveryDiagnostic;
    type Response = ();
    type Error = DeliveryError;

    fn execute(&self, diagnostic: DeliveryDiagnostic) -> Result<(), DeliveryError> {
        let a = diagnostic.advisory;
        let committed = self.0.with_session(|db| {
            db.call_bool(
                "SELECT forge_event_relay_api.record_max_delivery($1,$2,$3,$4,$5)",
                &[
                    &a.advisory_id,
                    &a.pool,
                    &a.sequence,
                    &a.deliveries,
                    &diagnostic.event,
                ],
            )
        })?;
        if !committed {
            return Err(DeliveryError::Contract("unconfirmed delivery diagnostic"));
        }
        Ok(())
    }
}

fn store_error(error: AdapterError) -> DeliveryError {
    DeliveryError::Store(error.to_string())
}

fn decode_workspace(row: &DatabaseRow) -> Result<DeliveryEvent, DeliveryError> {
    let invalid = |_| DeliveryError::Store("invalid pending workspace wakeup".into());
    let event = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: row.try_get("event_id").map_err(invalid)?,
        kind: DeliveryKind::WorkspaceWake {
            project: row.try_get("project_alias").map_err(invalid)?,
        },
    };
    event.validate()?;
    Ok(event)
}

fn decode_pending(row: &DatabaseRow) -> Result<DeliveryEvent, DeliveryError> {
    let invalid = || DeliveryError::Store("invalid pending JetStream event".into());
    let try_decode = || {
        let event_id = row.try_get("event_id")?;
        let shape: (
            Option<Uuid>,
            Option<String>,
            Option<String>,
            Option<Vec<String>>,
        ) = (
            row.try_get("task_id")?,
            row.try_get("profile")?,
            row.try_get("release_version")?,
            row.try_get("release_roles")?,
        );
        let kind = match shape {
            (Some(task_id), Some(profile), None, None) => {
                DeliveryKind::TaskDispatch { task_id, profile }
            }
            (None, None, Some(version), Some(roles)) => {
                DeliveryKind::ReleaseReady { version, roles }
            }
            _ => return Ok(None),
        };
        Ok::<_, crate::io_client::ColumnError>(Some(DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id,
            kind,
        }))
    };
    let event = try_decode().map_err(|_| invalid())?.ok_or_else(invalid)?;
    event.validate()?;
    Ok(event)
}

#[cfg(test)]
#[path = "tests/jetstream_outbox.rs"]
mod tests;
