//! Task delivery admission and acknowledgement over the durable claim boundary.

use super::{DeliveryError, DeliveryEvent, DeliveryKind};
use forge_core::io_client::IoClient;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimTask {
    pub event_id: Uuid,
    pub task_id: Uuid,
    pub profile: String,
}

/// A store returns a claim or resolution only after its transaction commits.
/// A deferred disposition leaves the notification available for redelivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimDisposition<L> {
    Acquired { task_id: Uuid, lease: L },
    Resolved { task_id: Uuid },
    Deferred,
}

/// The acknowledgement adapter is bound to the pulled notification and checks
/// these identities before acknowledging that delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcknowledgeTask {
    pub event_id: Uuid,
    pub task_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskDeliveryOutcome<L> {
    Acquired {
        lease: L,
        acknowledgment: Result<(), DeliveryError>,
    },
    Resolved {
        acknowledgment: Result<(), DeliveryError>,
    },
    Deferred,
}

pub struct TaskDeliveryConsumer<C, A> {
    claim: C,
    ack: A,
}

impl<C, A, L> TaskDeliveryConsumer<C, A>
where
    C: IoClient<Request = ClaimTask, Response = ClaimDisposition<L>, Error = DeliveryError>,
    A: IoClient<Request = AcknowledgeTask, Response = (), Error = DeliveryError>,
{
    pub fn new(claim: C, ack: A) -> Self {
        Self { claim, ack }
    }

    /// Admits one pulled task. A transport acknowledgement failure does not
    /// undo a committed lease or discard it from the outcome.
    pub fn consume(&self, event: DeliveryEvent) -> Result<TaskDeliveryOutcome<L>, DeliveryError> {
        event.validate()?;
        let DeliveryKind::TaskDispatch { task_id, profile } = event.kind else {
            return Err(DeliveryError::InvalidEvent("expected a task dispatch"));
        };
        let event_id = event.event_id;
        let acknowledge = || self.ack.execute(AcknowledgeTask { event_id, task_id });
        match self.claim.execute(ClaimTask {
            event_id,
            task_id,
            profile,
        })? {
            ClaimDisposition::Acquired {
                task_id: claimed,
                lease,
            } if claimed == task_id => Ok(TaskDeliveryOutcome::Acquired {
                lease,
                acknowledgment: acknowledge(),
            }),
            ClaimDisposition::Resolved { task_id: resolved } if resolved == task_id => {
                Ok(TaskDeliveryOutcome::Resolved {
                    acknowledgment: acknowledge(),
                })
            }
            ClaimDisposition::Deferred => Ok(TaskDeliveryOutcome::Deferred),
            _ => Err(DeliveryError::Contract(
                "claim disposition identifies another task",
            )),
        }
    }
}
