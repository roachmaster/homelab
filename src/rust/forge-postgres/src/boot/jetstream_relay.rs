//! Installed relay adapters for publishing committed rows and durably recording broker incidents.
use crate::jetstream_outbox::PgDeliveryAlerts;
use forge_clients::jetstream::{
    AcknowledgeClient, JetStreamSession, PublishRequest, PullClient, PullRequest,
    ADVISORY_CONSUMER, ADVISORY_STREAM,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{DeliveryError, DeliveryEvent, PublishReceipt};
use std::time::Duration;

pub struct Publisher<'a>(pub &'a JetStreamSession);

impl IoClient for Publisher<'_> {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let receipt = self
            .0
            .execute(PublishRequest {
                stream: event.stream().into(),
                subject: event.subject(),
                message_id: event.event_id.to_string(),
                payload: event.to_payload()?,
            })
            .map_err(|error| DeliveryError::Publisher(error.to_string()))?;
        Ok(PublishReceipt {
            stream: receipt.stream,
            sequence: receipt.sequence,
        })
    }
}

/// Consume one durable broker incident. An unconfirmed SQL write or lost
/// broker ACK is retried using the original server advisory identity.
pub fn consume_advisory(
    session: &JetStreamSession,
    store: &PgDeliveryAlerts,
) -> Result<(), DeliveryError> {
    let broker_error =
        |e: forge_clients::jetstream::JetStreamError| DeliveryError::Publisher(e.to_string());
    store.check_ready()?;
    let Some(message) = PullClient(session)
        .execute(PullRequest {
            stream: ADVISORY_STREAM,
            consumer: ADVISORY_CONSUMER.into(),
            wait: Duration::from_millis(100),
        })
        .map_err(broker_error)?
    else {
        return Ok(());
    };
    let ack = AcknowledgeClient {
        session,
        delivery: &message,
    };
    let result = forge_work::event_delivery::max_delivery::record_before_ack(
        message.subject(),
        message.payload(),
        |a| {
            session
                .original_dispatch_id(&message, &a.pool, a.sequence as u64)
                .map_err(broker_error)
        },
        store,
        || ack.execute(()).map_err(broker_error),
    );
    if result.is_err() {
        ack.retry_after(Duration::from_secs(5))
            .map_err(broker_error)?;
    }
    result
}
