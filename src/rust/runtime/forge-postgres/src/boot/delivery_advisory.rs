//! Record the server's delivery-limit advisory under the relay database role.
//! A pulled message owns its disposition handle for the entire observation.
use crate::jetstream_outbox::PgDeliveryAlerts;
use forge_work::event_delivery::{max_delivery::record_before_ack, DeliveryError};
use std::time::Duration;

/// Transport operations apply to exactly one server-issued advisory.
pub trait AdvisoryDelivery {
    fn subject(&self) -> &str;
    fn payload(&self) -> &[u8];
    fn original_event(&self, pool: &str, sequence: u64) -> Result<Option<String>, DeliveryError>;
    fn acknowledge(&self) -> Result<(), DeliveryError>;
    fn retry_after(&self, delay: Duration) -> Result<(), DeliveryError>;
}

/// Fetch one message from the relay's protected advisory durable.
pub trait AdvisoryPull {
    fn pull(&self, wait: Duration)
        -> Result<Option<Box<dyn AdvisoryDelivery + '_>>, DeliveryError>;
}

/// Check that the actual SQL sink is available before taking a delivery.
/// A confirmed diagnostic precedes ACK, including when a prior ACK was lost.
pub fn consume_advisory(
    transport: &impl AdvisoryPull,
    store: &PgDeliveryAlerts,
) -> Result<(), DeliveryError> {
    store.check_ready()?;
    let Some(message) = transport.pull(Duration::from_millis(100))? else {
        return Ok(());
    };
    let recorded = record_before_ack(
        message.subject(),
        message.payload(),
        |advisory| message.original_event(&advisory.pool, advisory.sequence as u64),
        store,
        || message.acknowledge(),
    );
    if recorded.is_err() {
        message.retry_after(Duration::from_secs(5))?;
    }
    recorded
}
