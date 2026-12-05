//! Drive the real PostgreSQL outbox adapter and delivery relay over scripted I/O.

use forge_core::io_client::IoClient;
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementResult, TransactionBody, TransactionMode,
};
use forge_postgres::jetstream_outbox::{PgDeliveryAlerts, PgOutbox};
use forge_postgres::{AdapterError, PgConfig};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, TASK_STREAM,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio_postgres::types::{FromSqlOwned, IsNull, Type};
use uuid::Uuid;

const FIRST: Uuid = Uuid::from_u128(3);
const LATE: Uuid = Uuid::from_u128(2);
const PROFILE: &str = "codex-primary";
const LIMIT: usize = 16;

#[derive(Debug)]
enum Sql {
    Pending(Vec<Uuid>),
    Confirm(Uuid),
    Prune(i32, Option<i32>),
    Alert(bool),
    WorkspacePending(Uuid),
    WorkspaceConfirm(Uuid),
}

#[derive(Default)]
struct Script {
    sql: VecDeque<Sql>,
    publications: VecDeque<(Uuid, bool)>,
    confirmed: Vec<(Uuid, Uuid)>,
    sessions: Vec<Uuid>,
}

#[derive(Clone, Default)]
struct Db(Arc<Mutex<Script>>);

impl SessionProvider for Db {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(Session {
            db: self.clone(),
            identity: None,
        }))
    }
}

struct Session {
    db: Db,
    identity: Option<Uuid>,
}

fn argument<T: FromSqlOwned>(request: &Statement<'_>, index: usize, kind: Type) -> T {
    let mut raw = Default::default();
    assert!(matches!(
        request.parameters[index]
            .to_sql_checked(&kind, &mut raw)
            .unwrap(),
        IsNull::No
    ));
    T::from_sql(&kind, &raw).unwrap()
}

fn row(event_id: Uuid) -> DatabaseRow {
    DatabaseRow::fixture(vec![
        FixtureColumn::new("event_id", Type::UUID, &event_id),
        FixtureColumn::new("task_id", Type::UUID, &event_id),
        FixtureColumn::new("profile", Type::TEXT, &PROFILE),
        FixtureColumn::new("release_version", Type::TEXT, &None::<String>),
        FixtureColumn::new("release_roles", Type::TEXT_ARRAY, &None::<Vec<String>>),
    ])
}

impl StatementClient for Session {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let mut script = self.db.0.lock().unwrap();
        let action = script.sql.pop_front().expect("unexpected outbox statement");
        if let Sql::Alert(confirmed) = action {
            assert_eq!(request.kind, StatementKind::OptionalRow);
            assert_eq!(
                request.sql,
                "SELECT forge_event_relay_api.record_max_delivery($1,$2,$3,$4,$5)"
            );
            assert_eq!(request.parameters.len(), 5);
            assert_eq!(argument::<String>(&request, 0, Type::TEXT), "receipt");
            assert_eq!(argument::<String>(&request, 1, Type::TEXT), PROFILE);
            assert_eq!(argument::<i64>(&request, 2, Type::INT8), 42);
            assert_eq!(argument::<i64>(&request, 3, Type::INT8), 8);
            assert_eq!(argument::<Uuid>(&request, 4, Type::UUID), FIRST);
            return Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                vec![FixtureColumn::new(
                    "record_max_delivery",
                    Type::BOOL,
                    &confirmed,
                )],
            ))));
        }
        if let Sql::Prune(limit, count) = action {
            assert_eq!(request.kind, StatementKind::OptionalRow);
            assert_eq!(
                request.sql,
                "SELECT forge_event_relay_api.prune_confirmed($1)"
            );
            assert_eq!(request.parameters.len(), 1);
            assert_eq!(argument::<i32>(&request, 0, Type::INT4), limit);
            return Ok(StatementResult::OptionalRow(count.map(|n| {
                DatabaseRow::fixture(vec![FixtureColumn::new("prune_confirmed", Type::INT4, &n)])
            })));
        }
        let relay = argument::<Uuid>(&request, 0, Type::UUID);
        assert!(!relay.is_nil());
        if let Some(expected) = self.identity {
            assert_eq!(relay, expected, "relay identity changed inside the session");
        } else {
            self.identity = Some(relay);
            script.sessions.push(relay);
        }
        match action {
            Sql::Prune(_, _) | Sql::Alert(_) => unreachable!(),
            Sql::WorkspacePending(id) => {
                assert_eq!(request.kind, StatementKind::Rows);
                assert_eq!(
                    request.sql,
                    "SELECT * FROM forge_event_relay_api.pending_workspace($1,$2)"
                );
                assert_eq!(request.parameters.len(), 2);
                assert_eq!(argument::<i32>(&request, 1, Type::INT4), LIMIT as i32);
                Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("event_id", Type::UUID, &id),
                    FixtureColumn::new("project_alias", Type::TEXT, &"homelab"),
                ])]))
            }
            Sql::WorkspaceConfirm(id) => {
                assert_eq!(request.kind, StatementKind::OptionalRow);
                assert_eq!(
                    request.sql,
                    "SELECT forge_event_relay_api.confirm_workspace($1,$2,$3,$4)"
                );
                assert_eq!(request.parameters.len(), 4);
                assert_eq!(argument::<Uuid>(&request, 1, Type::UUID), id);
                assert_eq!(
                    argument::<String>(&request, 2, Type::TEXT),
                    "FORGE_WORKSPACES"
                );
                assert_eq!(argument::<i64>(&request, 3, Type::INT8), 8);
                script.confirmed.push((relay, id));
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new("confirm_workspace", Type::BOOL, &true)],
                ))))
            }
            Sql::Pending(ids) => {
                assert_eq!(request.kind, StatementKind::Rows);
                assert_eq!(
                    request.sql,
                    "SELECT * FROM forge_event_relay_api.pending($1,$2)"
                );
                assert_eq!(request.parameters.len(), 2);
                assert_eq!(argument::<i32>(&request, 1, Type::INT4), LIMIT as i32);
                Ok(StatementResult::Rows(ids.into_iter().map(row).collect()))
            }
            Sql::Confirm(id) => {
                assert_eq!(request.kind, StatementKind::OptionalRow);
                assert_eq!(
                    request.sql,
                    "SELECT forge_event_relay_api.confirm($1,$2,$3,$4)"
                );
                assert_eq!(request.parameters.len(), 4);
                assert_eq!(argument::<Uuid>(&request, 1, Type::UUID), id);
                assert_eq!(argument::<String>(&request, 2, Type::TEXT), TASK_STREAM);
                assert_eq!(argument::<i64>(&request, 3, Type::INT8), 8);
                script.confirmed.push((relay, id));
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new("confirm", Type::BOOL, &true)],
                ))))
            }
        }
    }
}

impl SessionClient for Session {
    fn transaction(
        &mut self,
        _: TransactionMode,
        _: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        panic!("outbox uses independently committed SQL calls");
    }
}

struct Broker(Db);

impl IoClient for Broker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let (id, acknowledge) = self
            .0
             .0
            .lock()
            .unwrap()
            .publications
            .pop_front()
            .expect("unexpected broker publication");
        assert_eq!(event.event_id, id);
        assert_eq!(
            event.kind,
            DeliveryKind::TaskDispatch {
                task_id: id,
                profile: PROFILE.into()
            }
        );
        if acknowledge {
            Ok(PublishReceipt {
                stream: TASK_STREAM.into(),
                sequence: 8,
            })
        } else {
            Err(DeliveryError::Publisher(
                "acknowledgment unavailable".into(),
            ))
        }
    }
}

#[derive(Default)]
struct World {
    db: Db,
    results: Vec<Result<usize, DeliveryError>>,
}

impl World {
    fn relay(&self) -> OutboxRelay<PgOutbox, Broker> {
        let sessions = DatabaseSessionFactory::with_provider(
            PgConfig::new("relay-fixture"),
            Arc::new(self.db.clone()),
        );
        OutboxRelay::new(PgOutbox::with_sessions(sessions), Broker(self.db.clone()))
    }

    fn expect(
        &self,
        sql: impl IntoIterator<Item = Sql>,
        publications: impl IntoIterator<Item = (Uuid, bool)>,
    ) {
        let mut script = self.db.0.lock().unwrap();
        script.sql.extend(sql);
        script.publications.extend(publications);
    }

    fn confirmed(&self, expected: &[Uuid]) -> Result<(), String> {
        let script = self.db.0.lock().unwrap();
        let ids: Vec<_> = script.confirmed.iter().map(|(_, id)| *id).collect();
        ensure(
            script.sql.is_empty() && script.publications.is_empty() && ids == expected,
            format!(
                "expected confirmations {expected:?}, got {ids:?}; SQL pending: {:?}",
                script.sql
            ),
        )
    }
}

#[test]
fn postgres_outbox_edge_executes_over_scripted_sessions() {
    let steps = Steps::<World>::new()
        .given("PostgreSQL can retain committed events and their publication state", |world, _| {
            world.expect(
                [Sql::Pending(vec![FIRST]), Sql::Pending(vec![]), Sql::Pending(vec![FIRST]), Sql::Confirm(FIRST)],
                [(FIRST, false), (FIRST, true)],
            );
            Ok(())
        })
        .when("the relay restarts before publication is confirmed", |world, _| {
            let interrupted = world.relay();
            world.results.push(interrupted.run_once(LIMIT));
            let replacement = world.relay();
            world.results.push(replacement.run_once(LIMIT));
            world.results.push(replacement.run_once(LIMIT));
            Ok(())
        })
        .then("the relay can recover the same pending events with their original identities", |world, _| {
            world.confirmed(&[FIRST])?;
            let script = world.db.0.lock().unwrap();
            ensure(
                world.results == [Err(DeliveryError::Publisher("acknowledgment unavailable".into())), Ok(0), Ok(1)]
                    && script.sessions.len() == 2
                    && script.sessions[0] != script.sessions[1]
                    && script.confirmed[0].0 == script.sessions[1],
                "replacement relay did not wait for the event to become available under its own identity",
            )
        })
        .given("the relay can track publication by event identity", |world, _| {
            world.expect(
                [Sql::Pending(vec![FIRST]), Sql::Confirm(FIRST), Sql::Pending(vec![LATE]), Sql::Confirm(LATE)],
                [(FIRST, true), (LATE, true)],
            );
            Ok(())
        })
        .when("concurrent database transactions become visible in a different order from event allocation", |world, _| {
            let relay = world.relay();
            world.results.push(relay.run_once(LIMIT));
            world.results.push(relay.run_once(LIMIT));
            Ok(())
        })
        .then("every committed delivery event remains eligible until its own publication is confirmed", |world, _| {
            world.confirmed(&[FIRST, LATE])?;
            ensure(world.results == [Ok(1), Ok(1)], "lower event ID was lost")
        })
        .given("the relay can update the publication record for a specific committed event", |world, _| {
            world.expect(
                [Sql::Pending(vec![FIRST, LATE]), Sql::Confirm(FIRST)],
                [(FIRST, true), (LATE, false)],
            );
            Ok(())
        })
        .when("JetStream acknowledges that event's publication", |world, _| {
            let relay = world.relay();
            world.results.push(relay.run_once(LIMIT));
            Ok(())
        })
        .then("PostgreSQL records that event as published and other pending events remain eligible", |world, _| {
            world.confirmed(&[FIRST])?;
            ensure(matches!(world.results.as_slice(), [Err(DeliveryError::Publisher(_))]), "second event failure was lost")
        });
    let feature = include_str!("../features/forge_edge_database_outbox_relay.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 3);
}

#[test]
fn relay_retention_is_bounded_and_uses_only_the_owner_database_port() {
    let world = World::default();
    world.expect(
        [
            Sql::Prune(1, Some(1)),
            Sql::Prune(256, Some(0)),
            Sql::Prune(2, Some(3)),
            Sql::Prune(1, None),
            Sql::Prune(1, Some(-1)),
        ],
        [],
    );
    let relay = world.relay();
    for limit in [0, 257] {
        assert!(matches!(
            relay.prune_confirmed(limit),
            Err(DeliveryError::Contract(_))
        ));
    }
    assert_eq!(relay.prune_confirmed(1), Ok(1));
    assert_eq!(relay.prune_confirmed(256), Ok(0));
    for limit in [2, 1, 1] {
        assert_eq!(
            relay.prune_confirmed(limit),
            Err(DeliveryError::Contract("invalid database retention count"))
        );
    }
    world.confirmed(&[]).unwrap();
}

#[test]
fn workspace_merge_acknowledgment_loss_replays_the_same_event_before_confirming_the_outbox() {
    struct WorkspaceBroker(Db);
    impl IoClient for WorkspaceBroker {
        type Request = DeliveryEvent;
        type Response = PublishReceipt;
        type Error = DeliveryError;
        fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
            let (id, settled) = self
                .0
                 .0
                .lock()
                .unwrap()
                .publications
                .pop_front()
                .expect("unexpected wake");
            assert_eq!(event.event_id, id);
            assert_eq!(event.stream(), "FORGE_WORKSPACES");
            assert_eq!(event.subject(), "forge.workspaces.wake");
            let payload = event.to_payload()?;
            assert_eq!(DeliveryEvent::from_payload(&payload)?, event);
            assert_eq!(
                event.kind,
                DeliveryKind::WorkspaceWake {
                    project: "homelab".into()
                }
            );
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&payload)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .len(),
                4
            );
            if !settled {
                return Err(DeliveryError::Publisher("lost acknowledgment".into()));
            }
            Ok(PublishReceipt {
                stream: event.stream().into(),
                sequence: 8,
            })
        }
    }
    let world = World::default();
    world.expect(
        [
            Sql::WorkspacePending(FIRST),
            Sql::WorkspacePending(FIRST),
            Sql::WorkspaceConfirm(FIRST),
        ],
        [(FIRST, false), (FIRST, true)],
    );
    let sessions = DatabaseSessionFactory::with_provider(
        PgConfig::new("mission-control"),
        Arc::new(world.db.clone()),
    );
    let relay = OutboxRelay::new(
        PgOutbox::with_sessions(sessions).workspace_wakeups(),
        WorkspaceBroker(world.db.clone()),
    );
    assert!(matches!(
        relay.run_once(LIMIT),
        Err(DeliveryError::Publisher(_))
    ));
    assert!(world.db.0.lock().unwrap().confirmed.is_empty());
    assert_eq!(relay.run_once(LIMIT), Ok(1));
    world.confirmed(&[FIRST]).unwrap();
}

#[test]
fn broker_advisory_reaches_the_registered_sql_session_before_its_ack() {
    use forge_work::event_delivery::max_delivery::record_before_ack;
    let world = World::default();
    let store = PgDeliveryAlerts(PgOutbox::with_sessions(
        DatabaseSessionFactory::with_provider(
            PgConfig::new("relay-fixture"),
            Arc::new(world.db.clone()),
        ),
    ));
    world.expect([Sql::Alert(false), Sql::Alert(true), Sql::Alert(true)], []);
    let subject = format!("$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.{PROFILE}");
    let payload=serde_json::json!({"type":"io.nats.jetstream.advisory.v1.max_deliver","id":"receipt","stream":"FORGE_TASKS","consumer":PROFILE,"stream_seq":42,"deliveries":8}).to_string();
    let mut acks = 0;
    for (expected, remaining) in [(false, 2), (false, 1), (true, 0)] {
        let result = record_before_ack(
            &subject,
            payload.as_bytes(),
            |a| {
                assert_eq!((a.sequence, a.pool.as_str()), (42, PROFILE));
                Ok(Some(FIRST.to_string()))
            },
            &store,
            || {
                assert_eq!(world.db.0.lock().unwrap().sql.len(), remaining);
                acks += 1;
                if acks == 1 {
                    Err(DeliveryError::Publisher("ack response lost".into()))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.is_ok(), expected);
    }
    assert_eq!(acks, 2);
    assert!(world.db.0.lock().unwrap().sql.is_empty());
}
