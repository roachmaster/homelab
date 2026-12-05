//! Host-selected JetStream task delivery with PostgreSQL claim authority.

use crate::boot::open_session;
use crate::{worker::PgTaskClaim, worker_composition::pg_config_for, WorkerApi};
use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, JetStreamSession, PullClient, PullRequest, TASK_STREAM,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    consumer::{AcknowledgeTask, TaskDeliveryConsumer, TaskDeliveryOutcome},
    delivery_advice::{Advice, WatchedClaim},
    DeliveryError, DeliveryEvent, DeliveryKind,
};
use forge_work_worker::{
    config::WorkerConfig, error::WorkerError, lease::Lease, ports_store::WorkDeliveryPort,
};
use std::{fs, path::Path, time::Duration};
use uuid::Uuid;

pub struct WorkerDelivery {
    broker: JetStreamSession,
    store: WorkerApi,
    next_profile: usize,
}

impl WorkerDelivery {
    pub fn connect(
        config: &WorkerConfig,
        endpoint: &str,
        credential_dir: &Path,
    ) -> Result<Self, WorkerError> {
        let read = |key| {
            fs::read_to_string(credential_dir.join(key))
                .map(|value| value.trim().to_owned())
                .map_err(|_| {
                    WorkerError::Protocol(format!("JetStream worker {key} is unavailable"))
                })
        };
        let username = read("username")?;
        let password = read("password")?;
        if username != "worker" || password.is_empty() || password.len() > 1024 {
            return Err(WorkerError::Protocol(
                "invalid JetStream worker credentials".into(),
            ));
        }
        let broker = JetStreamSession::connect(
            endpoint,
            Credentials { username, password },
            "_INBOX.FORGE.WORKER",
        )
        .map_err(protocol)?;
        let store = open_session(pg_config_for(config, false))
            .map(WorkerApi::new)
            .map_err(crate::worker_adapter::map_err)?;
        Ok(Self {
            broker,
            store,
            next_profile: 0,
        })
    }
}

fn protocol(error: impl std::fmt::Display) -> WorkerError {
    WorkerError::Protocol(error.to_string())
}

struct BoundAck<'a> {
    request: AcknowledgeTask,
    client: AcknowledgeClient<'a>,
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
        self.client
            .execute(())
            .map_err(|error| DeliveryError::Publisher(error.to_string()))
    }
}

struct BoundAdvice<'a>(AcknowledgeClient<'a>);

impl IoClient for BoundAdvice<'_> {
    type Request = Advice;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, request: Advice) -> Result<(), DeliveryError> {
        match request {
            Advice::InProgress => self.0.progress(),
            Advice::RetryAfter(delay) => self.0.retry_after(delay),
        }
        .map_err(|error| DeliveryError::Publisher(error.to_string()))
    }
}

impl WorkDeliveryPort for WorkerDelivery {
    fn claim(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        profiles: &[String],
    ) -> Result<Option<Lease>, WorkerError> {
        if profiles.is_empty() {
            return Ok(None);
        }
        let profile = &profiles[self.next_profile % profiles.len()];
        self.next_profile = self.next_profile.wrapping_add(1);
        let Some(delivery) = PullClient(&self.broker)
            .execute(PullRequest {
                stream: TASK_STREAM,
                consumer: profile.clone(),
                wait: Duration::from_millis(250),
            })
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
            client: AcknowledgeClient {
                session: &self.broker,
                delivery: &delivery,
            },
        };
        let watch = WatchedClaim::new(
            PgTaskClaim::new(&mut self.store, worker_id, incarnation, profiles),
            BoundAdvice(AcknowledgeClient {
                session: &self.broker,
                delivery: &delivery,
            }),
            delivery.ack_wait(),
            delivery.delivery_count().map_err(protocol)?,
        )
        .map_err(protocol)?;
        let disposition = TaskDeliveryConsumer::new(watch, ack)
            .consume(event)
            .map_err(protocol)?;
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
