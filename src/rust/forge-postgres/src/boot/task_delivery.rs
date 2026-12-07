//! Installed worker composition shared by the native transport and branch fixtures.
use crate::io_client::task_notification::{DeliveryReply, TaskNotification, TaskPull};
use crate::{boot::DatabaseSessionFactory, worker::PgTaskClaim, AdapterError, WorkerApi};
use forge_core::{io_client::IoClient, provider::Factory};
use forge_work::event_delivery::{
    consumer::{
        AcknowledgeTask, ClaimDisposition, ClaimTask, TaskDeliveryConsumer, TaskDeliveryOutcome,
    },
    delivery_advice::{Advice, WatchedClaim},
    DeliveryError, DeliveryEvent, DeliveryKind,
};
use forge_work::worker::{error::WorkerError, lease::Lease, ports_store::WorkDeliveryPort};
use std::time::Duration;
use uuid::Uuid;

pub struct WorkerDelivery {
    broker: Box<dyn TaskPull>,
    sessions: DatabaseSessionFactory,
    connection: std::cell::RefCell<Option<WorkerApi>>,
    next_profile: usize,
}

impl WorkerDelivery {
    /// Acquire a schema-admitted session for the first claim and after a database outage.
    pub fn with_transport(broker: Box<dyn TaskPull>, sessions: DatabaseSessionFactory) -> Self {
        Self {
            broker,
            sessions,
            connection: Default::default(),
            next_profile: 0,
        }
    }
}

struct DeliveryClaim<'a> {
    sessions: &'a DatabaseSessionFactory,
    connection: &'a std::cell::RefCell<Option<WorkerApi>>,
    worker: &'a str,
    incarnation: Uuid,
    profiles: &'a [String],
}
impl IoClient for DeliveryClaim<'_> {
    type Request = ClaimTask;
    type Response = ClaimDisposition<Lease>;
    type Error = DeliveryError;
    fn execute(&self, request: ClaimTask) -> Result<Self::Response, DeliveryError> {
        let mut slot = self.connection.borrow_mut();
        let mut worker = match slot.take() {
            Some(healthy) => healthy,
            None => WorkerApi::new(self.sessions.create().map_err(|e| match e {
                AdapterError::Unavailable(reason) => DeliveryError::Unavailable(reason),
                other => DeliveryError::Store(other.to_string()),
            })?),
        };
        let result = PgTaskClaim::new(&mut worker, self.worker, self.incarnation, self.profiles)
            .execute(request);
        if result.is_ok() {
            *slot = Some(worker);
        }
        result
    }
}

fn protocol(error: impl std::fmt::Display) -> WorkerError {
    WorkerError::Protocol(error.to_string())
}

struct BoundAck<'a> {
    request: AcknowledgeTask,
    client: &'a dyn TaskNotification,
}
impl IoClient for BoundAck<'_> {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, request: AcknowledgeTask) -> Result<(), DeliveryError> {
        if request != self.request {
            return Err(DeliveryError::Contract(
                "acknowledgment does not identify the delivery",
            ));
        }
        self.client.execute(DeliveryReply::Acknowledge)
    }
}
struct BoundAdvice<'a>(&'a dyn TaskNotification);
impl IoClient for BoundAdvice<'_> {
    type Request = Advice;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, advice: Advice) -> Result<(), DeliveryError> {
        self.0.execute(DeliveryReply::Advise(advice))
    }
}

impl WorkerDelivery {
    /// Consume at most one broker delivery and retain its acknowledgment outcome.
    /// Empty and resolved pulls are distinct for broker and database reconciliation.
    pub fn consume_next(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        profiles: &[String],
    ) -> Result<Option<TaskDeliveryOutcome<Lease>>, WorkerError> {
        if profiles.is_empty() {
            return Ok(None);
        }
        let profile = &profiles[self.next_profile % profiles.len()];
        self.next_profile = self.next_profile.wrapping_add(1);
        let Some(delivery) = self
            .broker
            .pull(profile, Duration::from_millis(250))
            .map_err(protocol)?
        else {
            return Ok(None);
        };
        let event = DeliveryEvent::from_payload(delivery.payload()).map_err(protocol)?;
        let DeliveryKind::TaskDispatch {
            task_id,
            profile: event_profile,
        } = &event.kind
        else {
            return Err(protocol(
                "received a release notification on the task stream",
            ));
        };
        if event_profile != profile || event.subject() != delivery.subject() {
            return Err(protocol(
                "task notification does not match the selected worker profile",
            ));
        }
        let incarnation =
            Uuid::parse_str(incarnation).map_err(|_| protocol("invalid worker incarnation"))?;
        let ack = BoundAck {
            request: AcknowledgeTask {
                event_id: event.event_id,
                task_id: *task_id,
            },
            client: delivery.as_ref(),
        };
        let watch = WatchedClaim::new(
            DeliveryClaim {
                sessions: &self.sessions,
                connection: &self.connection,
                worker: worker_id,
                incarnation,
                profiles,
            },
            BoundAdvice(delivery.as_ref()),
            delivery.ack_wait(),
            delivery.delivery_count().map_err(protocol)?,
        )
        .map_err(protocol)?;
        let disposition = TaskDeliveryConsumer::new(watch, ack)
            .consume(event)
            .map_err(protocol)?;
        Ok(Some(disposition))
    }
}
impl WorkDeliveryPort for WorkerDelivery {
    fn claim(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        profiles: &[String],
    ) -> Result<Option<Lease>, WorkerError> {
        let Some(disposition) = self.consume_next(worker_id, incarnation, profiles)? else {
            return Ok(None);
        };
        match disposition {
            TaskDeliveryOutcome::Acquired {
                lease,
                acknowledgment,
            } => {
                if acknowledgment.is_err() {
                    eprintln!("JetStream did not confirm the task acknowledgment");
                }
                Ok(Some(lease))
            }
            TaskDeliveryOutcome::Resolved { acknowledgment } => {
                acknowledgment.map_err(protocol)?;
                Ok(None)
            }
            TaskDeliveryOutcome::Deferred => Ok(None),
        }
    }
}

#[cfg(test)]
#[path = "tests/jetstream_session_recovery.rs"]
mod tests;
