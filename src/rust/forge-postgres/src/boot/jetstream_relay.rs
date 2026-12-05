//! Installed relay adapters for publishing committed rows and durably recording broker incidents.
pub use super::delivery_advisory::consume_advisory;
use super::delivery_advisory::{AdvisoryDelivery, AdvisoryPull};
use forge_clients::jetstream::{
    AcknowledgeClient, Delivery, JetStreamError, JetStreamSession, PublishRequest, PullClient,
    PullRequest, ADVISORY_CONSUMER, ADVISORY_STREAM,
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

fn transport_error(error: JetStreamError) -> DeliveryError {
    DeliveryError::Publisher(error.to_string())
}

struct PulledAdvisory<'a> {
    session: &'a JetStreamSession,
    delivery: Delivery,
}

impl AdvisoryPull for JetStreamSession {
    fn pull(
        &self,
        wait: Duration,
    ) -> Result<Option<Box<dyn AdvisoryDelivery + '_>>, DeliveryError> {
        let message = PullClient(self)
            .execute(PullRequest {
                stream: ADVISORY_STREAM,
                consumer: ADVISORY_CONSUMER.into(),
                wait,
            })
            .map_err(transport_error)?;
        Ok(message.map(|delivery| {
            Box::new(PulledAdvisory {
                session: self,
                delivery,
            }) as Box<dyn AdvisoryDelivery>
        }))
    }
}

impl PulledAdvisory<'_> {
    fn reply(&self) -> AcknowledgeClient<'_> {
        AcknowledgeClient {
            session: self.session,
            delivery: &self.delivery,
        }
    }
}

impl AdvisoryDelivery for PulledAdvisory<'_> {
    fn subject(&self) -> &str {
        self.delivery.subject()
    }
    fn payload(&self) -> &[u8] {
        self.delivery.payload()
    }
    fn original_event(&self, pool: &str, sequence: u64) -> Result<Option<String>, DeliveryError> {
        self.session
            .original_dispatch_id(&self.delivery, pool, sequence)
            .map_err(transport_error)
    }
    fn acknowledge(&self) -> Result<(), DeliveryError> {
        self.reply().execute(()).map_err(transport_error)
    }
    fn retry_after(&self, delay: Duration) -> Result<(), DeliveryError> {
        self.reply().retry_after(delay).map_err(transport_error)
    }
}
