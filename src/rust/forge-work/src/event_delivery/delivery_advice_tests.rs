//! Exercise the consumer's real claim / advice / acknowledgement ordering.
use super::{Advice, WatchedClaim};
use crate::event_delivery::{
    consumer::{
        AcknowledgeTask, ClaimDisposition, ClaimTask, TaskDeliveryConsumer, TaskDeliveryOutcome,
    },
    DeliveryError, DeliveryEvent, DeliveryKind,
};
use forge_core::io_client::IoClient;
use std::{
    sync::{mpsc, Mutex},
    time::Duration,
};
use uuid::Uuid;

struct Claim<'a> {
    result: Result<ClaimDisposition<()>, DeliveryError>,
    first_progress: Option<mpsc::Receiver<()>>,
    history: &'a Mutex<Vec<&'static str>>,
}
impl IoClient for Claim<'_> {
    type Request = ClaimTask;
    type Response = ClaimDisposition<()>;
    type Error = DeliveryError;
    fn execute(&self, request: ClaimTask) -> Result<Self::Response, DeliveryError> {
        assert_eq!(request.event_id, Uuid::from_u128(1));
        if let Some(wait) = &self.first_progress {
            wait.recv_timeout(Duration::from_secs(5))
                .expect("consumer failed to renew before the bounded database wait");
        }
        self.history.lock().unwrap().push("database returned");
        self.result.clone()
    }
}
struct Broker<'a> {
    progress: Option<mpsc::Sender<()>>,
    history: &'a Mutex<Vec<&'static str>>,
    delay: Option<Duration>,
}
impl IoClient for Broker<'_> {
    type Request = Advice;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, request: Advice) -> Result<(), DeliveryError> {
        match request {
            Advice::InProgress => {
                self.history.lock().unwrap().push("renew");
                if let Some(send) = &self.progress {
                    let _ = send.send(());
                }
            }
            Advice::RetryAfter(delay) => {
                assert_eq!(Some(delay), self.delay);
                self.history.lock().unwrap().push("delayed NAK");
            }
        }
        Ok(())
    }
}
struct Final<'a>(&'a Mutex<Vec<&'static str>>);
impl IoClient for Final<'_> {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, request: AcknowledgeTask) -> Result<(), DeliveryError> {
        assert_eq!(request.task_id, Uuid::from_u128(2));
        self.0.lock().unwrap().push("final ack");
        Ok(())
    }
}
fn event() -> DeliveryEvent {
    DeliveryEvent {
        schema_version: 1,
        event_id: Uuid::from_u128(1),
        kind: DeliveryKind::TaskDispatch {
            task_id: Uuid::from_u128(2),
            profile: "codex-primary".into(),
        },
    }
}
#[test]
fn lost_database_connection_negatively_acknowledges_with_bounded_delay_and_no_execution() {
    for (n, delay) in [(1, 1), (2, 2), (5, 16), (90, 30)] {
        let history = Mutex::new(Vec::new());
        let claimant = Claim {
            result: Err(DeliveryError::Unavailable("disconnected".into())),
            first_progress: None,
            history: &history,
        };
        let watch = WatchedClaim::new(
            claimant,
            Broker {
                history: &history,
                progress: None,
                delay: Some(Duration::from_secs(delay)),
            },
            Duration::from_secs(30),
            n,
        )
        .unwrap();
        assert!(matches!(
            TaskDeliveryConsumer::new(watch, Final(&history)).consume(event()),
            Err(DeliveryError::Unavailable(_))
        ));
        assert_eq!(
            *history.lock().unwrap(),
            ["database returned", "delayed NAK"]
        );
    }
}
#[test]
fn progress_renews_while_claim_is_blocked_and_final_ack_follows_its_commit() {
    let history = Mutex::new(Vec::new());
    let (send, receive) = mpsc::channel();
    let claim = Claim {
        result: Ok(ClaimDisposition::Resolved {
            task_id: Uuid::from_u128(2),
        }),
        first_progress: Some(receive),
        history: &history,
    };
    let watch = WatchedClaim::new(
        claim,
        Broker {
            history: &history,
            progress: Some(send),
            delay: None,
        },
        Duration::from_millis(16),
        1,
    )
    .unwrap();
    let result = TaskDeliveryConsumer::new(watch, Final(&history))
        .consume(event())
        .unwrap();
    assert_eq!(
        result,
        TaskDeliveryOutcome::Resolved {
            acknowledgment: Ok(())
        }
    );
    let calls = history.lock().unwrap();
    assert_eq!(calls.first(), Some(&"renew"));
    assert_eq!(calls.last(), Some(&"final ack"));
    assert_eq!(calls.iter().filter(|x| **x == "final ack").count(), 1);
    assert!(
        calls
            .iter()
            .position(|x| *x == "database returned")
            .unwrap()
            > 0
    );
}
