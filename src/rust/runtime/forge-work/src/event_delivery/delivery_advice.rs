//! Broker delivery advice while the synchronous store resolves a task claim.
use super::consumer::{ClaimDisposition, ClaimTask};
use super::DeliveryError;
use forge_core::io_client::IoClient;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// Advice is scoped to the pulled message. It never acknowledges completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    InProgress,
    RetryAfter(Duration),
}

/// Decorate only the database call. The final acknowledgement is still owned
/// by TaskDeliveryConsumer after the store has returned a committed outcome.
pub struct WatchedClaim<C, A> {
    claim: C,
    advice: A,
    interval: Duration,
    delay: Duration,
}

impl<C, A> WatchedClaim<C, A> {
    pub fn new(
        claim: C,
        advice: A,
        ack_wait: Duration,
        delivery_count: i64,
    ) -> Result<Self, DeliveryError> {
        if ack_wait < Duration::from_millis(2) || delivery_count < 1 {
            return Err(DeliveryError::Contract(
                "invalid broker delivery window or attempt",
            ));
        }
        let exponent = (delivery_count - 1).min(5) as u32;
        Ok(Self {
            claim,
            advice,
            interval: ack_wait / 2,
            delay: Duration::from_secs((1u64 << exponent).min(30)),
        })
    }
}

impl<C, A, L> IoClient for WatchedClaim<C, A>
where
    C: IoClient<Request = ClaimTask, Response = ClaimDisposition<L>, Error = DeliveryError>,
    A: IoClient<Request = Advice, Response = (), Error = DeliveryError> + Sync,
{
    type Request = ClaimTask;
    type Response = ClaimDisposition<L>;
    type Error = DeliveryError;
    fn execute(&self, request: ClaimTask) -> Result<Self::Response, DeliveryError> {
        let advice = &self.advice;
        let interval = self.interval;
        let (done, completion) = mpsc::channel::<()>();
        let result = std::thread::scope(|scope| {
            scope.spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = completion.recv_timeout(interval) {
                    if advice.execute(Advice::InProgress).is_err() {
                        // PostgreSQL remains authoritative if a renewal is lost.
                        eprintln!("JetStream did not confirm claim progress");
                    }
                }
            });
            let result = self.claim.execute(request);
            drop(done);
            result
        });
        if matches!(
            &result,
            Err(DeliveryError::Unavailable(_)) | Ok(ClaimDisposition::Deferred)
        ) {
            self.advice.execute(Advice::RetryAfter(self.delay))?;
        }
        result
    }
}

#[cfg(test)]
#[path = "delivery_advice_tests.rs"]
mod tests;
