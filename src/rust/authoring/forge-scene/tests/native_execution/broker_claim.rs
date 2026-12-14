//! The broker message and SQL session are the external boundaries. The worker
//! factory drives claim decoding, acknowledgment and execution of the same lease.
use super::saga_worker_harness::saga_harness::{lock_db, SharedDb};
use super::saga_worker_harness::{RunnerScript, SagaWorkerStore};
use super::World;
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
use forge_work::event_delivery::{DeliveryError, DeliveryEvent, DeliveryKind};
use forge_work::worker::{config::WorkerConfig, ports_store::WorkerStorePort};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_postgres::types::{FromSqlOwned, Type};
use uuid::Uuid;

const FEATURE: &str = include_str!("../../features/forge_edge_jetstream_agent_proxies.feature");
const PROFILE: &str = "codex-author";

#[derive(Default)]
struct Observations {
    pulls: usize,
    commits: usize,
    acknowledgments: Vec<(usize, usize, String)>,
    awaiting_delivery: bool,
    lose_first_reply: bool,
}

#[derive(Clone)]
struct Wire {
    db: SharedDb,
    cfg: WorkerConfig,
    runner: RunnerScript,
    observed: Arc<Mutex<Observations>>,
}

impl Wire {
    fn event(&self) -> (Uuid, Uuid) {
        let db = lock_db(&self.db);
        let row = &db.events[0];
        (
            serde_json::from_value(row["event_id"].clone()).unwrap(),
            serde_json::from_value(row["task_id"].clone()).unwrap(),
        )
    }
}
struct Message {
    wire: Wire,
    subject: String,
    payload: Vec<u8>,
    count: i64,
}
impl TaskNotification for Message {
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn subject(&self) -> &str {
        &self.subject
    }
    fn ack_wait(&self) -> Duration {
        Duration::from_secs(30)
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
        assert_eq!(reply, DeliveryReply::Acknowledge);
        let (_, task_id) = self.wire.event();
        let db = lock_db(&self.wire.db);
        let attempt = db.tasks[&task_id.to_string()]["attempt_id"]
            .as_str()
            .unwrap();
        assert!(db.attempts.contains_key(attempt));
        let mut s = self.wire.observed.lock().unwrap();
        let commits = s.commits;
        s.acknowledgments.push((
            commits,
            self.wire.runner.invocations().len(),
            attempt.to_owned(),
        ));
        if s.lose_first_reply && self.count == 1 {
            return Err(DeliveryError::Unavailable("broker reply lost".into()));
        }
        Ok(())
    }
}
impl TaskPull for Wire {
    fn pull(
        &self,
        profile: &str,
        wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError> {
        assert_eq!((profile, wait), (PROFILE, Duration::from_millis(250)));
        let mut s = self.observed.lock().unwrap();
        if !std::mem::take(&mut s.awaiting_delivery) {
            return Ok(None);
        }
        s.pulls += 1;
        let count = s.pulls as i64;
        drop(s);
        let (event_id, task_id) = self.event();
        let event = DeliveryEvent {
            schema_version: 1,
            event_id,
            kind: DeliveryKind::TaskDispatch {
                task_id,
                profile: PROFILE.into(),
            },
        };
        Ok(Some(Box::new(Message {
            wire: self.clone(),
            subject: event.subject(),
            payload: event.to_payload()?,
            count,
        })))
    }
}
impl SessionProvider for Wire {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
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
        let snapshot = lock_db(&self.db).clone();
        let result = body(&mut Tx::new(self));
        if result.is_ok() {
            self.observed.lock().unwrap().commits += 1;
        } else {
            *lock_db(&self.db) = snapshot;
        }
        result
    }
}
fn param<T: FromSqlOwned>(stmt: &Statement<'_>, i: usize, ty: Type) -> T {
    let mut bytes = Default::default();
    assert!(matches!(
        stmt.parameters[i].to_sql_checked(&ty, &mut bytes).unwrap(),
        tokio_postgres::types::IsNull::No
    ));
    T::from_sql(&ty, &bytes).unwrap()
}
impl StatementClient for Wire {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        // The 0098 claim path (Q13c-11b-04a) consults active workspace orders
        // inside the claim transaction; this scenario has none, so the lookup
        // returns zero rows and the claim proceeds unreserved.
        if stmt.sql
            == "SELECT order_lease, intent FROM forge_kernel.active_workspace_claim_orders($1,$2)"
        {
            let _owner = param::<String>(&stmt, 0, Type::TEXT);
            let _project = param::<String>(&stmt, 1, Type::TEXT);
            return Ok(StatementResult::Rows(Vec::new()));
        }
        let col = match stmt.sql {
            "SELECT forge_schema_api.admit($1,$2)" => {
                FixtureColumn::new("admit", Type::TEXT, &"ready")
            }
            "SELECT forge_coding_worker_api.claim_dispatch($1,$2,$3,$4,$5)" => {
                let (event_id, task_id) = self.event();
                assert_eq!(param::<Uuid>(&stmt, 0, Type::UUID), event_id);
                assert_eq!(param::<Uuid>(&stmt, 1, Type::UUID), task_id);
                assert_eq!(param::<String>(&stmt, 2, Type::TEXT), PROFILE);
                let worker = param::<String>(&stmt, 3, Type::TEXT);
                assert_eq!(worker, self.cfg.worker_id);
                let incarnation = param::<Uuid>(&stmt, 4, Type::UUID);
                let mut store = SagaWorkerStore::new(self.db.clone(), self.cfg.clone());
                let value = match store
                    .claim(&worker, &incarnation.to_string(), &[PROFILE.into()])
                    .unwrap()
                {
                    Some(l) => {
                        assert_eq!(l.task_id, task_id.to_string());
                        json!({"disposition":"acquired","lease":{"task_id":l.task_id,"agent_profile":l.agent_profile,"mode":l.mode,"project_alias":l.project_alias,"base_revision":l.base_revision,"recipe":l.recipe,"prompt":l.prompt,"acceptance_criteria":l.acceptance_criteria,"attempt_id":l.attempt_id,"attempt_token":l.attempt_token,"lease_expires_at":l.lease_expires_at,"deadline_at":l.deadline_at,"worker_id":l.worker_id,"incarnation":l.incarnation,"unit_name":l.unit_name}})
                    }
                    None => json!({"disposition":"resolved"}),
                };
                FixtureColumn::new("claim_dispatch", Type::JSONB, &value)
            }
            "SELECT to_regprocedure($1) IS NOT NULL" => {
                assert_eq!(
                    param::<String>(&stmt, 0, Type::TEXT),
                    "forge_coding_worker_api.read_defect(uuid,uuid)"
                );
                FixtureColumn::new("present", Type::BOOL, &true)
            }
            "SELECT forge_coding_worker_api.read_defect($1, $2)" => {
                let id = param::<Uuid>(&stmt, 0, Type::UUID);
                let token = param::<Uuid>(&stmt, 1, Type::UUID);
                assert_eq!(
                    lock_db(&self.db).attempts[&id.to_string()]["attempt_token"],
                    token.to_string()
                );
                FixtureColumn::new(
                    "read_defect",
                    Type::JSONB,
                    &json!({"task_kind":"feature","defect":null}),
                )
            }
            sql => panic!("unexpected worker SQL: {sql}"),
        };
        Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
            vec![col],
        ))))
    }
}

#[derive(Default)]
struct Edge {
    world: World,
    observed: Arc<Mutex<Observations>>,
}
impl Edge {
    fn install(&mut self, lose_reply: bool) -> Result<(), String> {
        let db = self.world.db.clone();
        let runner = self.world.script.clone();
        let observed = self.observed.clone();
        self.world.assemble(Some(Box::new(move |cfg| {
            let wire = Wire {
                db: db.clone(),
                cfg: cfg.clone(),
                runner: runner.clone(),
                observed: observed.clone(),
            };
            Ok(Box::new(WorkerDelivery::with_transport(
                Box::new(wire.clone()),
                DatabaseSessionFactory::with_transport(
                    PgConfig {
                        user: "forge_coding_worker".into(),
                        ..PgConfig::new("mission-control")
                    },
                    Arc::new(wire),
                ),
            )))
        })))?;
        self.world.submit_plan()?;
        self.world.script.push_succeed(
            "# Implementation Plan\nVerify the shared worker claim.",
            "Completed plan",
        );
        self.observed.lock().unwrap().lose_first_reply = lose_reply;
        Ok(())
    }
    fn cycle(&mut self) -> Result<bool, String> {
        self.observed.lock().unwrap().awaiting_delivery = true;
        self.world
            .worker
            .as_mut()
            .unwrap()
            .worker
            .run_once()
            .map_err(|e| e.to_string())
    }
    fn settled(&self, redelivered: bool) -> Result<(), String> {
        let db = lock_db(&self.world.db);
        let id = self.world.task_id.unwrap();
        let task = &db.tasks[&id.to_string()];
        let runs = self.world.script.invocations();
        ensure(
            runs.len() == 1 && db.attempts.len() == 1 && task["status"] == "awaiting_review",
            "expected one settled runner attempt",
        )?;
        let lease = &runs[0];
        ensure(
            lease.task_id == id.to_string()
                && task["attempt_id"] == lease.attempt_id
                && db.attempts[&lease.attempt_id]["attempt_token"] == lease.attempt_token,
            "worker ran a different lease",
        )?;
        ensure(
            db.event_kinds(id) == ["queued", "started", "checkpoint", "awaiting_review"],
            "duplicate or missing lifecycle event",
        )?;
        let observed = self.observed.lock().unwrap();
        let mut expected = vec![(1, 0, lease.attempt_id.clone())];
        if redelivered {
            expected.push((2, 1, lease.attempt_id.clone()));
        }
        ensure(
            observed.acknowledgments == expected
                && observed.pulls == expected.len()
                && observed.commits == expected.len(),
            format!(
                "unexpected (commits, runner executions, attempt) at ACK: {:?}",
                observed.acknowledgments
            ),
        )
    }
}

#[test]
fn native_worker_starts_only_the_committed_broker_lease() {
    let steps=Steps::<Edge>::new()
        .given("eligible proxies can share a durable pull consumer",|w,_|w.install(false))
        .when("an idle proxy receives a task notification and commits its claim",|w,_|ensure(w.cycle()?,"worker did not start"))
        .then("the proxy acknowledges the delivery and starts the leased attempt",|w,_|w.settled(false))
        .given("a proxy can check the task and attempt in PostgreSQL before starting work",|w,_|w.install(true))
        .when("a duplicate notification arrives after a claim or completion has committed",|w,_|{
            ensure(w.cycle()?,"lost broker response discarded a committed lease")?;
            ensure(!w.cycle()?,"duplicate started a worker")
        })
        .then("the delivery is acknowledged against the durable disposition and no duplicate attempt starts",|w,_|w.settled(true));
    verify_scenarios(
        FEATURE,
        &steps,
        &[
            "An idle proxy acknowledges a task after its claim commits",
            "Transport redelivery preserves an existing task attempt",
        ],
    )
    .unwrap();
}
