//! Compose the task consumer and PostgreSQL claim adapter over scripted I/O.

#[allow(dead_code)]
#[path = "bdd_forge_postgres_boot/scripted_db.rs"]
mod scripted_db;

use forge_core::{io_client::IoClient, provider::Factory};
use forge_postgres::{boot::DatabaseSessionFactory, worker::PgTaskClaim, PgConfig, WorkerApi};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::event_delivery::consumer::{
    AcknowledgeTask, TaskDeliveryConsumer, TaskDeliveryOutcome,
};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION,
};
use forge_work::worker::lease::Lease;
use scripted_db::{jsonb_row, BoundParam, ExpectedStatement, ScriptedDatabase, TransactionOutcome};
use serde_json::json;
use std::{cell::RefCell, sync::Arc};
use uuid::Uuid;

const BROKER_FEATURE: &str =
    include_str!("../../../runtime/forge-work/features/task_dispatch_claim.feature");
const PROXY_FEATURE: &str =
    include_str!("../../../runtime/forge-work/worker/features/task_dispatch_claim.feature");
const POSTGRES_FEATURE: &str =
    include_str!("../../../runtime/forge-postgres/features/task_dispatch_claim.feature");
const SQL: &str = "SELECT forge_coding_worker_api.claim_dispatch($1,$2,$3,$4,$5)";
const EVENT: Uuid = Uuid::from_u128(31);
const TASK: Uuid = Uuid::from_u128(32);
const INCARNATION: Uuid = Uuid::from_u128(33);
const PROFILE: &str = "codex-primary";
const WORKER: &str = "proxy-fixture";

#[derive(Default)]
struct World {
    db: ScriptedDatabase,
    acknowledgments: RefCell<Vec<AcknowledgeTask>>,
    outcome: Option<Result<TaskDeliveryOutcome<Lease>, DeliveryError>>,
}

struct Broker<'a>(&'a World);

impl IoClient for Broker<'_> {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;

    fn execute(&self, request: AcknowledgeTask) -> Result<(), DeliveryError> {
        assert_eq!(
            self.0.db.transactions()[0].outcome,
            TransactionOutcome::Committed
        );
        self.0.acknowledgments.borrow_mut().push(request);
        Ok(())
    }
}

impl World {
    fn reply(&self, disposition: &str) {
        self.db.expect_tx(
            forge_postgres::io_client::TransactionMode::Default,
            [ExpectedStatement::optional_row(
                SQL,
                vec![
                    BoundParam::Uuid(EVENT),
                    BoundParam::Uuid(TASK),
                    BoundParam::text(PROFILE),
                    BoundParam::text(WORKER),
                    BoundParam::Uuid(INCARNATION),
                ],
                Some(jsonb_row(
                    "claim_dispatch",
                    &json!({"disposition": disposition}),
                )),
            )],
        );
    }

    fn assert_transaction(&self, outcome: TransactionOutcome) -> Result<(), String> {
        self.db.verify_consumed()?;
        let transactions = self.db.transactions();
        ensure(
            transactions.len() == 1 && transactions[0].outcome == outcome,
            format!("unexpected claim transaction: {transactions:?}"),
        )
    }
}

#[test]
fn proxy_settles_a_task_delivery_using_the_postgres_claim_transaction() {
    let steps = Steps::<World>::new()
        .given("PostgreSQL can recognize a previously resolved task event", |world, _| {
            world.reply("resolved");
            Ok(())
        })
        .given("PostgreSQL can defer an eligible profile when work cannot be claimed", |world, _| {
            world.reply("deferred");
            Ok(())
        })
        .given("PostgreSQL can return an invalid claim disposition", |world, _| {
            world.reply("unrecognized");
            Ok(())
        })
        .when("the proxy consumes the task notification", |world, _| {
            let session = DatabaseSessionFactory::with_provider(
                PgConfig::new("fixture"),
                Arc::new(world.db.clone()),
            )
            .create()
            .map_err(|error| error.to_string())?;
            let mut worker = WorkerApi::new(session);
            let profiles = [PROFILE.to_string()];
            let claim = PgTaskClaim::new(&mut worker, WORKER, INCARNATION, &profiles);
            let consumer = TaskDeliveryConsumer::new(claim, Broker(world));
            world.outcome = Some(consumer.consume(DeliveryEvent {
                schema_version: DELIVERY_SCHEMA_VERSION,
                event_id: EVENT,
                kind: DeliveryKind::TaskDispatch {
                    task_id: TASK,
                    profile: PROFILE.into(),
                },
            }));
            Ok(())
        })
        .then("the exact event and task are acknowledged after the claim transaction commits", |world, _| {
            world.assert_transaction(TransactionOutcome::Committed)?;
            ensure(
                world.acknowledgments.borrow().as_slice() == [AcknowledgeTask { event_id: EVENT, task_id: TASK }],
                "the broker did not acknowledge the resolved delivery exactly once",
            )
        })
        .then("the consumer returns no new lease", |world, _| {
            ensure(matches!(&world.outcome, Some(Ok(TaskDeliveryOutcome::Resolved { acknowledgment: Ok(()) }))), "expected a resolved delivery")
        })
        .then("the deferred claim commits without an acknowledgment or a new lease", |world, _| {
            world.assert_transaction(TransactionOutcome::Committed)?;
            ensure(
                matches!(&world.outcome, Some(Ok(TaskDeliveryOutcome::Deferred))) && world.acknowledgments.borrow().is_empty(),
                "expected deferred delivery without acknowledgment",
            )
        })
        .then("the claim transaction rolls back and the consumer returns an error without acknowledgment", |world, _| {
            world.assert_transaction(TransactionOutcome::RolledBack)?;
            ensure(
                matches!(&world.outcome, Some(Err(DeliveryError::Store(message))) if message.contains("Unknown JetStream claim disposition"))
                    && world.acknowledgments.borrow().is_empty(),
                "expected an unknown disposition error without acknowledgment",
            )
        })
        .then("the claim transaction commits a resolved verdict for the exact event and task", |world, _| {
            world.assert_transaction(TransactionOutcome::Committed)?;
            ensure(matches!(&world.outcome, Some(Ok(TaskDeliveryOutcome::Resolved { .. }))), "expected resolved verdict")
        })
        .then("the transaction commits a deferred verdict without a new lease", |world, _| {
            world.assert_transaction(TransactionOutcome::Committed)?;
            ensure(matches!(&world.outcome, Some(Ok(TaskDeliveryOutcome::Deferred))), "expected deferred verdict")
        })
        .then("the invalid reply rolls back the transaction and returns a store error", |world, _| {
            world.assert_transaction(TransactionOutcome::RolledBack)?;
            ensure(
                matches!(&world.outcome, Some(Err(DeliveryError::Store(message))) if message.contains("Unknown JetStream claim disposition")),
                "expected the adapter to reject the invalid reply",
            )
        });
    for feature in [POSTGRES_FEATURE, BROKER_FEATURE, PROXY_FEATURE] {
        assert_eq!(
            verify(feature, &steps)
                .unwrap_or_else(|error| panic!("{error}"))
                .scenarios,
            3
        );
    }
}
