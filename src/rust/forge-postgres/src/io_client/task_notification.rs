//! Broker I/O boundary for a pulled task notification. Only its originating
//! session may acknowledge the delivery, renew it or request redelivery.
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{delivery_advice::Advice, DeliveryError};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryReply {
    Acknowledge,
    Advise(Advice),
}

/// The broker keeps the disposition handle bound to these bytes and its session.
pub trait TaskNotification:
    IoClient<Request = DeliveryReply, Response = (), Error = DeliveryError> + Sync
{
    fn subject(&self) -> &str;
    fn payload(&self) -> &[u8];
    fn ack_wait(&self) -> Duration;
    fn delivery_count(&self) -> Result<i64, DeliveryError>;
}

/// Pull at most one message from the configured task stream and requested durable.
pub trait TaskPull: Send {
    fn pull(
        &self,
        profile: &str,
        wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError>;
}
