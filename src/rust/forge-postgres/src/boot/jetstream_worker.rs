//! Native task broker transport. Retain the pulled message and the session
//! that issued it for every acknowledgement or renewal.
use crate::{
    boot::DatabaseSessionFactory,
    io_client::task_notification::{DeliveryReply, TaskNotification, TaskPull},
    worker_composition::pg_config_for,
};
use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, Delivery, JetStreamSession, PullClient, PullRequest,
    TASK_STREAM,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{delivery_advice::Advice, DeliveryError};
use forge_work::worker::{config::WorkerConfig, error::WorkerError};
use std::{fs, path::Path, time::Duration};

pub use super::task_delivery::WorkerDelivery;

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
        .map_err(|e| WorkerError::Protocol(e.to_string()))?;
        let sessions = DatabaseSessionFactory::new(pg_config_for(config, false));
        Ok(Self::with_sessions(broker, sessions))
    }

    pub fn with_sessions(broker: JetStreamSession, sessions: DatabaseSessionFactory) -> Self {
        Self::with_transport(Box::new(broker), sessions)
    }
}

struct Pulled<'a> {
    session: &'a JetStreamSession,
    delivery: Delivery,
}
impl TaskPull for JetStreamSession {
    fn pull(
        &self,
        profile: &str,
        wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError> {
        let delivery = PullClient(self)
            .execute(PullRequest {
                stream: TASK_STREAM,
                consumer: profile.into(),
                wait,
            })
            .map_err(|e| DeliveryError::Publisher(e.to_string()))?;
        Ok(delivery.map(|delivery| {
            Box::new(Pulled {
                session: self,
                delivery,
            }) as Box<dyn TaskNotification>
        }))
    }
}
impl TaskNotification for Pulled<'_> {
    fn subject(&self) -> &str {
        self.delivery.subject()
    }
    fn payload(&self) -> &[u8] {
        self.delivery.payload()
    }
    fn ack_wait(&self) -> Duration {
        self.delivery.ack_wait()
    }
    fn delivery_count(&self) -> Result<i64, DeliveryError> {
        self.delivery
            .delivery_count()
            .map_err(|e| DeliveryError::Publisher(e.to_string()))
    }
}
impl IoClient for Pulled<'_> {
    type Request = DeliveryReply;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, reply: DeliveryReply) -> Result<(), DeliveryError> {
        let ack = AcknowledgeClient {
            session: self.session,
            delivery: &self.delivery,
        };
        match reply {
            DeliveryReply::Acknowledge => ack.execute(()),
            DeliveryReply::Advise(Advice::InProgress) => ack.progress(),
            DeliveryReply::Advise(Advice::RetryAfter(delay)) => ack.retry_after(delay),
        }
        .map_err(|e| DeliveryError::Publisher(e.to_string()))
    }
}
