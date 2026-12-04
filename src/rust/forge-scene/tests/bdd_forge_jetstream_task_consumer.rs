use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::event_delivery::consumer::{
    AcknowledgeTask, ClaimDisposition, ClaimTask, TaskDeliveryConsumer, TaskDeliveryOutcome,
};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/forge_jetstream_task_consumer.feature");
const TASK: Uuid = Uuid::from_u128(1);
const EVENT: Uuid = Uuid::from_u128(2);
const LEASE: Uuid = Uuid::from_u128(3);

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Claim(ClaimTask),
    Ack(AcknowledgeTask),
}

#[derive(Default)]
struct Ports {
    claims: VecDeque<Result<ClaimDisposition<Uuid>, DeliveryError>>,
    effects: Vec<Effect>,
    ack_unavailable: bool,
}

#[derive(Default)]
struct World {
    ports: Rc<RefCell<Ports>>,
    outcomes: Vec<Result<TaskDeliveryOutcome<Uuid>, DeliveryError>>,
}

impl World {
    fn deliver(&mut self) {
        let consumer =
            TaskDeliveryConsumer::new(Claims(self.ports.clone()), Ack(self.ports.clone()));
        self.outcomes.push(consumer.consume(DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: EVENT,
            kind: DeliveryKind::TaskDispatch {
                task_id: TASK,
                profile: "codex-primary".into(),
            },
        }));
    }
}

struct Claims(Rc<RefCell<Ports>>);

impl IoClient for Claims {
    type Request = ClaimTask;
    type Response = ClaimDisposition<Uuid>;
    type Error = DeliveryError;

    fn execute(&self, request: ClaimTask) -> Result<Self::Response, DeliveryError> {
        let mut ports = self.0.borrow_mut();
        ports.effects.push(Effect::Claim(request));
        ports.claims.pop_front().expect("scripted claim required")
    }
}

struct Ack(Rc<RefCell<Ports>>);

impl IoClient for Ack {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;

    fn execute(&self, request: AcknowledgeTask) -> Result<(), DeliveryError> {
        let mut ports = self.0.borrow_mut();
        ports.effects.push(Effect::Ack(request));
        if ports.ack_unavailable {
            return Err(DeliveryError::Publisher(
                "acknowledgment unavailable".into(),
            ));
        }
        Ok(())
    }
}

fn expected_claim() -> Effect {
    Effect::Claim(ClaimTask {
        event_id: EVENT,
        task_id: TASK,
        profile: "codex-primary".into(),
    })
}

fn expected_ack() -> Effect {
    Effect::Ack(AcknowledgeTask {
        event_id: EVENT,
        task_id: TASK,
    })
}

#[test]
fn jetstream_task_consumer_contract() {
    let deliver = |world: &mut World, _: &[String]| {
        world.deliver();
        Ok(())
    };
    let steps = Steps::new()
        .given("PostgreSQL can grant a lease for the notified task", |world: &mut World, _| {
            world.ports.borrow_mut().claims.push_back(Ok(ClaimDisposition::Acquired { task_id: TASK, lease: LEASE }));
            Ok(())
        })
        .when("an agent receives the eligible delivery", deliver)
        .then("the claim precedes acknowledgment for the same event and task", |world, _| {
            ensure(world.ports.borrow().effects == [expected_claim(), expected_ack()], "wrong task or premature ACK")
        })
        .then("the agent receives the committed lease", |world, _| {
            ensure(world.outcomes == [Ok(TaskDeliveryOutcome::Acquired { lease: LEASE, acknowledgment: Ok(()) })], "lost committed lease")
        })
        .given("the task store can identify a notification whose work is already resolved", |world, _| {
            world.ports.borrow_mut().claims.push_back(Ok(ClaimDisposition::Resolved { task_id: TASK }));
            Ok(())
        })
        .when("JetStream redelivers the completed notification", deliver)
        .then("Forge acknowledges the delivery and returns the recorded disposition without a lease", |world, _| {
            ensure(
                world.outcomes == [Ok(TaskDeliveryOutcome::Resolved { acknowledgment: Ok(()) })]
                    && world.ports.borrow().effects == [expected_claim(), expected_ack()],
                "duplicate delivery was neither resolved nor acknowledged",
            )
        })
        .given("the task store can be unavailable and later defer ownership", |world, _| {
            world.ports.borrow_mut().claims.extend([
                Err(DeliveryError::Store("connection timed out".into())),
                Ok(ClaimDisposition::Deferred),
            ]);
            Ok(())
        })
        .when("Forge consumes the delivery during both temporary conditions", |world, _| {
            world.deliver();
            world.deliver();
            Ok(())
        })
        .then("neither attempt acknowledges the event and the delivery remains eligible for retry", |world, _| {
            ensure(
                matches!(world.outcomes.as_slice(), [Err(DeliveryError::Store(_)), Ok(TaskDeliveryOutcome::Deferred)])
                    && world.ports.borrow().effects == [expected_claim(), expected_claim()],
                "an uncommitted disposition caused an acknowledgment",
            )
        })
        .given("the task store can return a response carrying a different task identity", |world, _| {
            world.ports.borrow_mut().claims.push_back(Ok(ClaimDisposition::Acquired { task_id: EVENT, lease: LEASE }));
            Ok(())
        })
        .when("Forge consumes the task notification", deliver)
        .then("the relay reports a claim contract failure and leaves the delivery unacknowledged", |world, _| {
            ensure(
                matches!(world.outcomes.as_slice(), [Err(DeliveryError::Contract(_))])
                    && world.ports.borrow().effects == [expected_claim()],
                "a different task's lease settled the delivery",
            )
        })
        .given("the agent can acquire a lease while the broker acknowledgment is unavailable", |world, _| {
            let mut ports = world.ports.borrow_mut();
            ports.claims.push_back(Ok(ClaimDisposition::Acquired { task_id: TASK, lease: LEASE }));
            ports.ack_unavailable = true;
            Ok(())
        })
        .when("the claim commits and acknowledging the delivery fails", deliver)
        .then("the agent receives its durable lease with the acknowledgment failure", |world, _| {
            ensure(
                matches!(world.outcomes.as_slice(), [Ok(TaskDeliveryOutcome::Acquired { lease, acknowledgment: Err(DeliveryError::Publisher(_)) })] if *lease == LEASE)
                    && world.ports.borrow().effects == [expected_claim(), expected_ack()],
                "broker failure discarded a committed lease",
            )
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 5);
}
