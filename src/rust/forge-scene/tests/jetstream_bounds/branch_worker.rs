//! Branch proof of the installed pull → database → broker reply path.
//! Only the session-bound broker message and PostgreSQL statements are scripted.
use super::FEATURE;
use forge_core::io_client::IoClient;
use forge_postgres::{
    boot::{task_delivery::WorkerDelivery, DatabaseSessionFactory},
    io_client::{
        task_notification::{DeliveryReply, TaskNotification, TaskPull},
        DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
        StatementResult, TransactionBody, TransactionMode,
    },
    AdapterError, PgConfig, Tx,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::event_delivery::{
    consumer::TaskDeliveryOutcome, delivery_advice::Advice, DeliveryError, DeliveryEvent,
    DeliveryKind,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use tokio_postgres::types::{FromSqlOwned, Type};
use uuid::Uuid;

const PROFILE: &str = "grok-primary";
const INSTANCE: &str = "92628374-bb8d-4558-9d2c-41940a934607";
const EVENT: Uuid = Uuid::from_u128(31);
const TASK: Uuid = Uuid::from_u128(32);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Effect {
    Pull(i64),
    Connect,
    Claim,
    Commit,
    Reply(i64, DeliveryReply),
}
#[derive(Default)]
struct State {
    deliveries: VecDeque<(i64, i64, DeliveryEvent)>,
    disconnected: bool,
    contended: bool,
    history: Vec<Effect>,
    deadline: Option<Instant>,
    extended: bool,
}
#[derive(Clone, Default)]
struct Wire {
    shared: Arc<(Mutex<State>, Condvar)>,
}

fn task_event(profile: &str) -> DeliveryEvent {
    DeliveryEvent {
        schema_version: 1,
        event_id: EVENT,
        kind: DeliveryKind::TaskDispatch {
            task_id: TASK,
            profile: profile.into(),
        },
    }
}

struct Message {
    wire: Wire,
    sequence: i64,
    count: i64,
    payload: Vec<u8>,
    subject: String,
    window: Duration,
}
impl TaskNotification for Message {
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn subject(&self) -> &str {
        &self.subject
    }
    fn ack_wait(&self) -> Duration {
        self.window
    }
    fn delivery_count(&self) -> Result<i64, DeliveryError> {
        Ok(self.count)
    }
}
impl IoClient for Message {
    type Request = DeliveryReply;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, reply: DeliveryReply) -> Result<(), DeliveryError> {
        let (state, signal) = &*self.wire.shared;
        let mut s = state.lock().unwrap();
        if reply == DeliveryReply::Advise(Advice::InProgress) {
            assert!(s.contended && s.history.contains(&Effect::Claim));
            let now = Instant::now();
            let deadline = s.deadline.unwrap();
            if !s.extended {
                assert!(
                    now >= deadline - self.window / 2 && now < deadline,
                    "first renewal outside the broker's second half window"
                );
            }
            s.deadline = Some(now + self.window);
            s.extended = true;
            signal.notify_one();
        }
        s.history.push(Effect::Reply(self.sequence, reply));
        Ok(())
    }
}
impl TaskPull for Wire {
    fn pull(
        &self,
        profile: &str,
        wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError> {
        assert_eq!(profile, PROFILE);
        assert_eq!(wait, Duration::from_millis(250));
        let mut s = self.shared.0.lock().unwrap();
        let Some((sequence, count, event)) = s.deliveries.pop_front() else {
            return Ok(None);
        };
        let window = Duration::from_secs(2);
        s.deadline = Some(Instant::now() + window);
        s.history.push(Effect::Pull(sequence));
        Ok(Some(Box::new(Message {
            wire: self.clone(),
            sequence,
            count,
            subject: event.subject(),
            payload: event.to_payload()?,
            window,
        })))
    }
}
impl SessionProvider for Wire {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        let mut s = self.shared.0.lock().unwrap();
        s.history.push(Effect::Connect);
        if s.disconnected {
            return Err(AdapterError::Unavailable(
                "fixture database unavailable".into(),
            ));
        }
        Ok(Box::new(self.clone()))
    }
}
impl SessionClient for Wire {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        body(&mut Tx::new(self))?;
        self.shared.0.lock().unwrap().history.push(Effect::Commit);
        Ok(())
    }
}
fn parameter<T: FromSqlOwned>(stmt: &Statement<'_>, index: usize, ty: Type) -> T {
    let mut raw = Default::default();
    assert!(matches!(
        stmt.parameters[index]
            .to_sql_checked(&ty, &mut raw)
            .unwrap(),
        tokio_postgres::types::IsNull::No
    ));
    T::from_sql(&ty, &raw).unwrap()
}
impl StatementClient for Wire {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let field = match stmt.sql {
            "SELECT forge_schema_api.admit($1,$2)" => {
                FixtureColumn::new("admit", Type::TEXT, &"ready")
            }
            "SELECT forge_coding_worker_api.claim_dispatch($1,$2,$3,$4,$5)" => {
                assert_eq!(parameter::<Uuid>(&stmt, 0, Type::UUID), EVENT);
                assert_eq!(parameter::<Uuid>(&stmt, 1, Type::UUID), TASK);
                assert_eq!(parameter::<String>(&stmt, 2, Type::TEXT), PROFILE);
                assert_eq!(parameter::<String>(&stmt, 3, Type::TEXT), "branch-worker");
                assert_eq!(
                    parameter::<Uuid>(&stmt, 4, Type::UUID).to_string(),
                    INSTANCE
                );
                let (mutex, signal) = &*self.shared;
                let mut s = mutex.lock().unwrap();
                s.history.push(Effect::Claim);
                if s.contended {
                    let (observed, _) = signal
                        .wait_timeout_while(s, Duration::from_secs(5), |s| !s.extended)
                        .unwrap();
                    assert!(observed.extended, "claim did not receive a broker renewal");
                }
                FixtureColumn::new(
                    "claim_dispatch",
                    Type::JSONB,
                    &serde_json::json!({"disposition":"resolved"}),
                )
            }
            sql => panic!("unexpected task or retry mutation: {sql}"),
        };
        Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
            vec![field],
        ))))
    }
}

#[derive(Default)]
struct World {
    wire: Wire,
    worker: Option<WorkerDelivery>,
    failed: bool,
    recovered: bool,
    before_recovery: Vec<Effect>,
}
impl World {
    fn setup(&mut self, contended: bool) {
        let mut s = self.wire.shared.0.lock().unwrap();
        s.disconnected = !contended;
        s.contended = contended;
        s.deliveries.push_back((17, 2, task_event(PROFILE)));
        drop(s);
        self.install();
    }
    fn install(&mut self) {
        self.worker = Some(WorkerDelivery::with_transport(
            Box::new(self.wire.clone()),
            DatabaseSessionFactory::with_transport(
                PgConfig {
                    user: "forge_coding_worker".into(),
                    ..PgConfig::new("mission-control")
                },
                Arc::new(self.wire.clone()),
            ),
        ));
    }
    fn consume(&mut self) -> Result<bool, String> {
        self.worker
            .as_mut()
            .unwrap()
            .consume_next("branch-worker", INSTANCE, &[PROFILE.into()])
            .map(|o| {
                matches!(
                    o,
                    Some(TaskDeliveryOutcome::Resolved {
                        acknowledgment: Ok(())
                    })
                )
            })
            .map_err(|e| e.to_string())
    }
    fn history(&self) -> Vec<Effect> {
        self.wire.shared.0.lock().unwrap().history.clone()
    }
}

#[test]
fn admitted_task_worker_renews_contended_claims_and_delays_outage_retries() {
    let steps=Steps::<World>::new()
        .given("a JetStream pull consumer can issue delayed negative acknowledgments when PostgreSQL is unreachable",|w,_|{w.setup(false);Ok(())})
        .when("a proxy receives a task notification during a temporary PostgreSQL connection outage",|w,_|{
            w.failed=w.consume().is_err();
            w.before_recovery=w.history();
            {let mut s=w.wire.shared.0.lock().unwrap();s.disconnected=false;s.deliveries.push_back((17,3,task_event(PROFILE)));}
            w.recovered=w.consume()?;Ok(())
        })
        .then("the consumer negatively acknowledges the delivery with a bounded backoff delay rather than tight-loop redelivering",|w,_|{
            ensure(w.failed && w.before_recovery==[Effect::Pull(17),Effect::Connect,Effect::Reply(17,DeliveryReply::Advise(Advice::RetryAfter(Duration::from_secs(2))))],
                "outage did not NAK the original message with the second-delivery delay")})
        .then("the task's execution retry budget in PostgreSQL remains untouched",|w,_|{
            ensure(w.recovered && w.history()[w.before_recovery.len()..]==[Effect::Pull(17),Effect::Connect,Effect::Claim,Effect::Commit,Effect::Reply(17,DeliveryReply::Acknowledge)],
                "outage dispatched an execution attempt or recovery acknowledged before the resolved claim committed")})
        .given("a consumer can send JetStream in-progress advisories while awaiting a contended database lock",|w,_|{w.setup(true);Ok(())})
        .when("PostgreSQL claim resolution takes longer than half the consumer ack_wait window",|w,_|{w.recovered=w.consume()?;Ok(())})
        .then("the consumer extends the broker delivery lease before ack_wait expires so another proxy cannot pull a duplicate",|w,_|{
            let h=w.history();
            ensure(w.recovered && w.wire.shared.0.lock().unwrap().extended && h.starts_with(&[Effect::Pull(17),Effect::Connect,Effect::Claim])
                && h[3..h.len()-2].iter().all(|e|e==&Effect::Reply(17,DeliveryReply::Advise(Advice::InProgress)))
                && h.ends_with(&[Effect::Commit,Effect::Reply(17,DeliveryReply::Acknowledge)]),"renewal did not keep the outstanding claim bound until commit")
        });
    verify_scenarios(
        FEATURE,
        &steps,
        &[
            "Database unavailability negatively acknowledges with backoff delay",
            "Slow claim resolution extends JetStream ack_wait with in-progress heartbeats",
        ],
    )
    .unwrap();
}

#[test]
fn a_message_for_another_pool_never_opens_postgres_or_acknowledges() {
    let mut w = World::default();
    w.setup(false);
    w.wire
        .shared
        .0
        .lock()
        .unwrap()
        .deliveries
        .front_mut()
        .unwrap()
        .2 = task_event("other-pool");
    assert!(w.consume().unwrap_err().contains("selected worker profile"));
    assert_eq!(w.history(), [Effect::Pull(17)]);
}

#[path = "duplicate_window.rs"]
mod duplicate_window;

#[path = "branch_advisory.rs"]
mod branch_advisory;

#[test]
fn a_database_outage_defers_the_same_delivery_without_charging_an_attempt() {
    const EDGE: &str = include_str!("../../features/forge_edge_jetstream_agent_proxies.feature");
    let steps = Steps::<World>::new()
        .given(
            "JetStream can redeliver a notification lacking a committed disposition",
            |w, _| {
                w.setup(false);
                Ok(())
            },
        )
        .when(
            "an agent receives the notification during a database outage",
            |w, _| {
                w.failed = w.consume().is_err();
                w.before_recovery = w.history();
                Ok(())
            },
        )
        .then(
            "the notification remains eligible for redelivery after the outage",
            |w, _| {
                ensure(
                    w.failed
                        && w.before_recovery
                            == [
                                Effect::Pull(17),
                                Effect::Connect,
                                Effect::Reply(
                                    17,
                                    DeliveryReply::Advise(Advice::RetryAfter(Duration::from_secs(
                                        2,
                                    ))),
                                ),
                            ],
                    "delivery lost its delayed retry",
                )?;
                {
                    let mut s = w.wire.shared.0.lock().unwrap();
                    s.disconnected = false;
                    s.deliveries.push_back((17, 3, task_event(PROFILE)));
                }
                w.recovered = w.consume()?;
                ensure(w.recovered, "redelivery did not resolve")
            },
        )
        .then(
            "Forge preserves the task's retry budget until a work attempt runs",
            |w, _| {
                ensure(
                    w.history()[w.before_recovery.len()..]
                        == [
                            Effect::Pull(17),
                            Effect::Connect,
                            Effect::Claim,
                            Effect::Commit,
                            Effect::Reply(17, DeliveryReply::Acknowledge),
                        ],
                    "expected one disposition and no retry-budget mutation",
                )
            },
        );
    verify_scenarios(
        EDGE,
        &steps,
        &["A delivery can be retried while PostgreSQL is unavailable"],
    )
    .unwrap();
}
