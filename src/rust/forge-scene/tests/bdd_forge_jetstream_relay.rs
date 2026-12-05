use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, OutboxRequest, OutboxResponse,
    PublishReceipt, RelayRetry, DELIVERY_SCHEMA_VERSION, RELEASE_STREAM, TASK_STREAM,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/forge_jetstream_relay.feature");
const TASK_EVENT: Uuid = Uuid::from_u128(3);
const RELEASE_EVENT: Uuid = Uuid::from_u128(4);
const DELAYED_EVENT: Uuid = Uuid::from_u128(2);

fn task(event_id: Uuid) -> DeliveryEvent {
    DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id: Uuid::from_u128(1),
            profile: "codex-primary".into(),
        },
    }
}

fn release() -> DeliveryEvent {
    DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: RELEASE_EVENT,
        kind: DeliveryKind::ReleaseReady {
            version: "1.2.3".into(),
            roles: vec!["portal".into(), "mcp".into()],
        },
    }
}

#[derive(Clone, Copy, Default)]
enum PublisherBehavior {
    #[default]
    Acknowledge,
    LoseAcknowledgment,
    Refuse,
    WrongStream,
    MissingSequence,
}

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Publish(DeliveryEvent),
    Confirm(Uuid),
}

#[derive(Default)]
struct Records {
    committed: Vec<DeliveryEvent>,
    confirmed: Vec<Uuid>,
    effects: Vec<Effect>,
    behavior: PublisherBehavior,
    fail_confirmation: bool,
}

#[derive(Default)]
struct World {
    records: Rc<RefCell<Records>>,
    result: Option<Result<usize, DeliveryError>>,
    first_result: Option<Result<usize, DeliveryError>>,
    pending_after_uncertain_publish: bool,
    decoded: Option<Result<DeliveryEvent, DeliveryError>>,
}

impl World {
    fn turn(&mut self) {
        let relay = OutboxRelay::new(Store(self.records.clone()), Publisher(self.records.clone()));
        self.result = Some(relay.run_once(16));
    }
}

struct Store(Rc<RefCell<Records>>);

impl IoClient for Store {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        let mut records = self.0.borrow_mut();
        match request {
            OutboxRequest::PruneConfirmed { .. } => {
                panic!("unexpected maintenance in publication turn")
            }
            OutboxRequest::Pending { limit } => Ok(OutboxResponse::Pending(
                records
                    .committed
                    .iter()
                    .filter(|event| !records.confirmed.contains(&event.event_id))
                    .take(limit)
                    .cloned()
                    .collect(),
            )),
            OutboxRequest::Confirm { event_id, .. } => {
                records.effects.push(Effect::Confirm(event_id));
                if std::mem::take(&mut records.fail_confirmation) {
                    return Err(DeliveryError::Store("confirmation write failed".into()));
                }
                records.confirmed.push(event_id);
                Ok(OutboxResponse::Confirmed)
            }
        }
    }
}

struct Publisher(Rc<RefCell<Records>>);

impl IoClient for Publisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, request: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let mut records = self.0.borrow_mut();
        let mut stream = request.stream();
        records.effects.push(Effect::Publish(request));
        match records.behavior {
            PublisherBehavior::LoseAcknowledgment => {
                return Err(DeliveryError::Publisher("acknowledgment timed out".into()));
            }
            PublisherBehavior::Refuse if stream == TASK_STREAM => {
                return Err(DeliveryError::Publisher("stream full".into()))
            }
            PublisherBehavior::Acknowledge
            | PublisherBehavior::Refuse
            | PublisherBehavior::MissingSequence => {}
            PublisherBehavior::WrongStream => stream = RELEASE_STREAM,
        }
        Ok(PublishReceipt {
            stream: stream.into(),
            sequence: u64::from(!matches!(
                records.behavior,
                PublisherBehavior::MissingSequence
            )),
        })
    }
}

#[test]
fn jetstream_relay_contract() {
    let steps = Steps::<World>::new()
        .given(
            "the outbox can supply committed task and release events",
            |world, _| {
                world.records.borrow_mut().committed = vec![task(TASK_EVENT), release()];
                Ok(())
            },
        )
        .when("the relay publishes the pending batch", |world, _| {
            world.turn();
            Ok(())
        })
        .then(
            "the broker receives a typed notification for each expected stream",
            |world, _| {
                let records = world.records.borrow();
                let published: Vec<_> = records
                    .effects
                    .iter()
                    .filter_map(|effect| match effect {
                        Effect::Publish(event) => Some(event),
                        Effect::Confirm(_) => None,
                    })
                    .collect();
                ensure(world.result == Some(Ok(2)), "both events must be published")?;
                ensure(
                    published
                        .iter()
                        .map(|event| event.stream())
                        .collect::<Vec<_>>()
                        == [TASK_STREAM, RELEASE_STREAM],
                    "wrong event stream",
                )?;
                ensure(
                    published
                        .iter()
                        .map(|event| event.subject())
                        .collect::<Vec<_>>()
                        == ["forge.tasks.dispatch.codex-primary", "forge.releases.ready"],
                    "wrong event subject",
                )?;
                for event in published {
                    let encoded = event.to_payload().map_err(|error| error.to_string())?;
                    ensure(
                        DeliveryEvent::from_payload(&encoded).as_ref() == Ok(event),
                        "event payload failed its typed round trip",
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "each event is confirmed in PostgreSQL after its own acknowledgment",
            |world, _| {
                ensure(
                    world.records.borrow().effects
                        == [
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Confirm(TASK_EVENT),
                            Effect::Publish(release()),
                            Effect::Confirm(RELEASE_EVENT),
                        ],
                    "confirmation must follow the matching publication",
                )
            },
        )
        .given(
            "JetStream can accept a publication while its acknowledgment is lost",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed.push(task(TASK_EVENT));
                records.behavior = PublisherBehavior::LoseAcknowledgment;
                Ok(())
            },
        )
        .when(
            "the relay restarts after the uncertain publish",
            |world, _| {
                world.turn();
                world.first_result = world.result.take();
                {
                    let mut records = world.records.borrow_mut();
                    world.pending_after_uncertain_publish = records.confirmed.is_empty();
                    records.behavior = PublisherBehavior::Acknowledge;
                }
                world.turn();
                Ok(())
            },
        )
        .then(
            "the event remains pending until an acknowledgment is received",
            |world, _| {
                ensure(
                    matches!(&world.first_result, Some(Err(DeliveryError::Publisher(_))))
                        && world.pending_after_uncertain_publish
                        && world.records.borrow().confirmed == [TASK_EVENT],
                    "a missing acknowledgment must leave the event pending until retry succeeds",
                )
            },
        )
        .then(
            "the broker receives the same event identity on each delivery attempt",
            |world, _| {
                ensure(
                    world.records.borrow().effects
                        == [
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Confirm(TASK_EVENT),
                        ],
                    "the retry must not change the publication identity",
                )
            },
        )
        .given(
            "JetStream can refuse a committed event when its stream is full",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed.push(task(TASK_EVENT));
                records.behavior = PublisherBehavior::Refuse;
                Ok(())
            },
        )
        .when(
            "the relay attempts publication during backpressure",
            |world, _| {
                world.turn();
                Ok(())
            },
        )
        .then(
            "the event retains its pending status and the relay reports a publication failure",
            |world, _| {
                let records = world.records.borrow();
                ensure(
                matches!(&world.result, Some(Err(DeliveryError::Publisher(_))))
                    && records.committed == [task(TASK_EVENT)]
                    && records.effects == [Effect::Publish(task(TASK_EVENT))],
                "a refusal must preserve the pending record without reemitting on the same turn",
            )
            },
        )
        .given(
            "JetStream can accept release events while the task stream is full",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed = vec![task(TASK_EVENT), task(DELAYED_EVENT), release()];
                records.behavior = PublisherBehavior::Refuse;
                Ok(())
            },
        )
        .then(
            "the relay confirms the release and leaves both tasks pending",
            |world, _| {
                let records = world.records.borrow();
                ensure(
                    records.effects
                        == [
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Publish(release()),
                            Effect::Confirm(RELEASE_EVENT),
                        ]
                        && records.confirmed == [RELEASE_EVENT],
                    "the relay must skip the blocked stream and confirm the independent event",
                )
            },
        )
        .then(
            "the relay reports the first task publication failure",
            |world, _| {
                ensure(
                    world.result == Some(Err(DeliveryError::Publisher("stream full".into()))),
                    "the successful release must preserve the reported task error",
                )
            },
        )
        .given(
            "the publisher can return an acknowledgment for an unrelated stream",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed.push(task(TASK_EVENT));
                records.behavior = PublisherBehavior::WrongStream;
                Ok(())
            },
        )
        .when("the relay receives the mismatched receipt", |world, _| {
            world.turn();
            Ok(())
        })
        .then(
            "the durable record stays pending with a contract failure",
            |world, _| {
                ensure(
                    matches!(&world.result, Some(Err(DeliveryError::Contract(_))))
                        && world.records.borrow().confirmed.is_empty(),
                    "the relay accepted an acknowledgment from another stream",
                )
            },
        )
        .given(
            "the outbox can supply an event with an unsupported schema version",
            |world, _| {
                let invalid = DeliveryEvent {
                    schema_version: 99,
                    ..task(DELAYED_EVENT)
                };
                world.records.borrow_mut().committed = vec![task(TASK_EVENT), invalid];
                Ok(())
            },
        )
        .when("the relay reads that pending batch", |world, _| {
            world.turn();
            Ok(())
        })
        .then(
            "the relay reports a validation error before dispatch or confirmation",
            |world, _| {
                ensure(
                    matches!(&world.result, Some(Err(DeliveryError::InvalidEvent(_))))
                        && world.records.borrow().effects.is_empty(),
                    "a malformed event caused a broker or confirmation side effect",
                )
            },
        )
        .given(
            "different transactions can commit delivery records out of allocation order",
            |world, _| {
                world.records.borrow_mut().committed.push(task(TASK_EVENT));
                Ok(())
            },
        )
        .when(
            "the relay processes the earlier commit and later discovers the delayed record",
            |world, _| {
                world.turn();
                world
                    .records
                    .borrow_mut()
                    .committed
                    .push(task(DELAYED_EVENT));
                world.turn();
                Ok(())
            },
        )
        .then(
            "both records are individually confirmed under their original identities",
            |world, _| {
                ensure(
                    world.records.borrow().confirmed == [TASK_EVENT, DELAYED_EVENT],
                    "the relay skipped the delayed lower identity",
                )
            },
        )
        .given(
            "a notification consumer can require one canonical event identity",
            |_, _| Ok(()),
        )
        .when(
            "a serialized notification repeats the event ID field",
            |world, _| {
                let encoded = task(TASK_EVENT)
                    .to_payload()
                    .map_err(|error| error.to_string())?;
                let encoded = String::from_utf8(encoded).map_err(|error| error.to_string())?;
                let encoded = format!(r#"{{"event_id":"{DELAYED_EVENT}",{}"#, &encoded[1..]);
                world.decoded = Some(DeliveryEvent::from_payload(encoded.as_bytes()));
                Ok(())
            },
        )
        .then(
            "the delivery envelope is rejected during validation",
            |world, _| {
                ensure(
                    matches!(&world.decoded, Some(Err(DeliveryError::InvalidEvent(_)))),
                    "duplicate JSON field was accepted",
                )
            },
        )
        .given(
            "the outbox can supply the same event twice in a pending batch",
            |world, _| {
                world.records.borrow_mut().committed =
                    vec![task(TASK_EVENT), release(), task(TASK_EVENT)];
                Ok(())
            },
        )
        .then(
            "the relay rejects the batch and records no publication or confirmation",
            |world, _| {
                ensure(
                    world.result
                        == Some(Err(DeliveryError::Contract(
                            "store returned duplicate event identities",
                        )))
                        && world.records.borrow().effects.is_empty(),
                    "a duplicate must fail the whole batch before any effect",
                )
            },
        )
        .given(
            "the publisher can acknowledge a stream without assigning a sequence",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed.push(task(TASK_EVENT));
                records.behavior = PublisherBehavior::MissingSequence;
                Ok(())
            },
        )
        .given(
            "the outbox can fail to record a confirmation after publication",
            |world, _| {
                let mut records = world.records.borrow_mut();
                records.committed = vec![task(TASK_EVENT), release()];
                records.fail_confirmation = true;
                Ok(())
            },
        )
        .when(
            "the relay retries after the failed store write",
            |world, _| {
                world.turn();
                world.first_result = world.result.take();
                {
                    let records = world.records.borrow();
                    ensure(
                        records.effects
                            == [
                                Effect::Publish(task(TASK_EVENT)),
                                Effect::Confirm(TASK_EVENT),
                            ]
                            && records.confirmed.is_empty(),
                        "confirmation failure must leave the event pending and stop this batch",
                    )?;
                }
                world.turn();
                Ok(())
            },
        )
        .then(
            "the relay reports the store failure and eventually confirms both committed events",
            |world, _| {
                ensure(
                    world.first_result
                        == Some(Err(DeliveryError::Store(
                            "confirmation write failed".into(),
                        )))
                        && world.result == Some(Ok(2))
                        && world.records.borrow().confirmed == [TASK_EVENT, RELEASE_EVENT],
                    "the next turn should recover both pending events after the store error",
                )
            },
        )
        .then(
            "the already published event retains its identity on retry",
            |world, _| {
                ensure(
                    world.records.borrow().effects
                        == [
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Confirm(TASK_EVENT),
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Confirm(TASK_EVENT),
                            Effect::Publish(release()),
                            Effect::Confirm(RELEASE_EVENT),
                        ],
                    "retry must keep event identity and finish acknowledgments in order",
                )
            },
        )
        .given("the outbox can supply a committed release and lose its first confirmation write", |world, _| {
            let mut records = world.records.borrow_mut();
            records.committed = vec![release()];
            records.fail_confirmation = true;
            Ok(())
        })
        .when("a fresh relay reconciles that release after the store failure", |world, _| {
            world.turn();
            world.first_result = world.result.take();
            world.turn();
            Ok(())
        })
        .then("the relay publishes the same release identity again and records a single successful confirmation", |world, _| {
            let records = world.records.borrow();
            ensure(
                world.first_result == Some(Err(DeliveryError::Store("confirmation write failed".into())))
                    && world.result == Some(Ok(1))
                    && records.confirmed == [RELEASE_EVENT]
                    && records.effects == [
                        Effect::Publish(release()),
                        Effect::Confirm(RELEASE_EVENT),
                        Effect::Publish(release()),
                        Effect::Confirm(RELEASE_EVENT),
                    ],
                "replacement relay changed the release identity or lost the pending release",
            )
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 12);
}

#[derive(Default)]
struct RelayEdgeWorld {
    delivery: World,
    delay: RelayRetry,
    delays: Vec<Duration>,
}

fn retry_publication(world: &mut RelayEdgeWorld) -> Result<(), String> {
    for _ in 0..6 {
        world.delivery.turn();
        let result = &world.delivery.result;
        let records = world.delivery.records.borrow();
        ensure(
            matches!(result, Some(Err(DeliveryError::Publisher(_))))
                && records.committed == [task(TASK_EVENT)]
                && records.confirmed.is_empty(),
            "a failed publication settled or removed the committed task",
        )?;
        world.delays.push(world.delay.failure_delay());
    }
    world.delivery.records.borrow_mut().behavior = PublisherBehavior::Acknowledge;
    world.delivery.turn();
    ensure(world.delivery.result == Some(Ok(1)), "retry did not settle")?;
    world.delay.reset();
    Ok(())
}

#[test]
fn relay_to_jetstream_edge_uses_stable_publication_and_bounded_retry() {
    let steps = Steps::<RelayEdgeWorld>::new()
        .given(
            "the relay can request an acknowledged JetStream publication",
            |world, _| {
                world
                    .delivery
                    .records
                    .borrow_mut()
                    .committed
                    .push(task(TASK_EVENT));
                Ok(())
            },
        )
        .when(
            "it receives a successful publish acknowledgment for a committed event",
            |world, _| {
                world.delivery.turn();
                Ok(())
            },
        )
        .then("Forge records publication for that event ID", |world, _| {
            let records = world.delivery.records.borrow();
            ensure(
                world.delivery.result == Some(Ok(1))
                    && records.effects
                        == [
                            Effect::Publish(task(TASK_EVENT)),
                            Effect::Confirm(TASK_EVENT),
                        ]
                    && records.confirmed == [TASK_EVENT],
                "expected one matching confirmation after publication",
            )
        })
        .given(
            "the relay can keep an event pending across a rejected or uncertain publication",
            |_, _| Ok(()),
        )
        .when(
            "JetStream refuses the publish or its acknowledgment is lost",
            |world, _| {
                for behavior in [
                    PublisherBehavior::Refuse,
                    PublisherBehavior::LoseAcknowledgment,
                ] {
                    *world = RelayEdgeWorld::default();
                    {
                        let mut records = world.delivery.records.borrow_mut();
                        records.committed.push(task(TASK_EVENT));
                        records.behavior = behavior;
                    }
                    retry_publication(world)?;
                    let records = world.delivery.records.borrow();
                    ensure(
                        records
                            .effects
                            .iter()
                            .take(7)
                            .all(|effect| *effect == Effect::Publish(task(TASK_EVENT)))
                            && records.effects.len() == 8
                            && records.effects.last() == Some(&Effect::Confirm(TASK_EVENT)),
                        "a refusal or lost acknowledgment changed the publication identity",
                    )?;
                    ensure(
                        world.delays == [2, 4, 8, 16, 32, 32].map(Duration::from_secs)
                            && !world.delay.recovering(),
                        "backoff did not increase, cap and reset",
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "Forge retries the same publication identity after the configured backoff",
            |world, _| {
                ensure(
                    world.delays.last() == Some(&Duration::from_secs(32)),
                    "retry delay missing",
                )
            },
        )
        .then(
            "the task remains durable in PostgreSQL throughout the outage",
            |world, _| {
                ensure(
                    world.delivery.records.borrow().committed == [task(TASK_EVENT)],
                    "committed event missing",
                )
            },
        );
    let feature = include_str!("../features/forge_edge_outbox_relay_jetstream.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 2);
}
