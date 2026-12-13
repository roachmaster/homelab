//! Branch tests exercise the exact claim and broker-advice ordering. Protected
//! bindings additionally inspect the disposable database under the real relay role.
use forge_core::io_client::IoClient;
use forge_postgres::{
    jetstream_outbox::{PgDeliveryAlerts, PgOutbox},
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    worker::{PgTaskClaim, WorkerApi},
    PgConfig, PgSession,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::event_delivery::{
    consumer::{
        AcknowledgeTask, ClaimDisposition, ClaimTask, TaskDeliveryConsumer, TaskDeliveryOutcome,
    },
    delivery_advice::{Advice, WatchedClaim},
    max_delivery::record_before_ack,
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    time::Duration,
};
use uuid::Uuid;

const POOL: &str = "muse-db-primary";
const FEATURE: &str = include_str!("../features/forge_jetstream_consumer_bounds.feature");
const SUBJECT: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.muse-db-primary";
type Effects = Mutex<Vec<Advice>>;

struct DelayedClaim(Option<mpsc::Receiver<()>>);
impl IoClient for DelayedClaim {
    type Request = ClaimTask;
    type Response = ClaimDisposition<()>;
    type Error = DeliveryError;
    fn execute(&self, r: ClaimTask) -> Result<Self::Response, Self::Error> {
        if let Some(wait) = &self.0 {
            wait.recv_timeout(Duration::from_secs(5))
                .expect("renewal before the bound");
            Ok(ClaimDisposition::Resolved { task_id: r.task_id })
        } else {
            Err(DeliveryError::Unavailable("connection refused".into()))
        }
    }
}
struct BrokerAdvice<'a>(&'a Effects, Option<mpsc::Sender<()>>);
impl IoClient for BrokerAdvice<'_> {
    type Request = Advice;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, a: Advice) -> Result<(), DeliveryError> {
        self.0.lock().unwrap().push(a);
        if let (Advice::InProgress, Some(send)) = (a, &self.1) {
            let _ = send.send(());
        }
        Ok(())
    }
}
struct Ack<'a>(&'a RefCell<Vec<(Uuid, u64)>>, u64);
impl IoClient for Ack<'_> {
    type Request = AcknowledgeTask;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, a: AcknowledgeTask) -> Result<(), DeliveryError> {
        self.0.borrow_mut().push((a.event_id, self.1));
        Ok(())
    }
}
struct NoPublish;
impl IoClient for NoPublish {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;
    fn execute(&self, _: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        panic!("pruning attempted to republish")
    }
}

#[derive(Default)]
struct World {
    root: PathBuf,
    owner: String,
    task: Uuid,
    event: Uuid,
    kept: Uuid,
    advice: Effects,
    ack: RefCell<Vec<(Uuid, u64)>>,
    temporary: bool,
    resolved: usize,
    pruned: usize,
    advisory_acks: usize,
    history: Value,
}
impl World {
    fn config(&self, role: &str) -> PgConfig {
        PgConfig {
            host: self.root.display().to_string(),
            user: role.into(),
            ..PgConfig::new(&self.owner)
        }
    }
    fn admin(&self) -> PgSession {
        PgSession::connect(self.config("postgres")).unwrap()
    }
    fn seed(&mut self, root: &Path) {
        self.seed_events(root, true)
    }
    fn seed_events(&mut self, root: &Path, include_followup: bool) {
        self.root = root.to_owned();
        self.owner = format!("fixture-{}", Uuid::new_v4());
        let mut db = self.admin();
        db.execute_count(
            "INSERT INTO forge_agent.jetstream_relay_owners(owner_id) VALUES($1)",
            &[&self.owner],
        )
        .unwrap();
        db.execute_count(
            "INSERT INTO forge_agent.delivery_projects(owner_id, project_alias, repository) VALUES($1, 'homelab', 'fixture/homelab')",
            &[&self.owner],
        )
        .unwrap();
        self.task = Uuid::new_v4();
        self.event = Uuid::new_v4();
        self.kept = Uuid::new_v4();
        db.in_tx(|tx|{
            let recipe=json!({"version":2,"backend":"muse","model":"external-runner","resource_profile":"forge-external-db-v1","mode":"plan","generation_token_limit":null,"policy_digest":"a".repeat(64)});
            tx.execute_count("INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,
                title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
                VALUES($1,'homelab',$2,'fixture',repeat('a',64),repeat('b',40),'plan',$3,'fixture','fixture','fixture',$4,repeat('a',64),'queued',1,false)",
                &[&self.owner,&self.task,&POOL,&recipe])?;
            for (seq,kind,event) in [(1_i64,"queued",self.event),(2,"resumed",self.kept)].into_iter().take(if include_followup {2} else {1}) {
                tx.execute_count("INSERT INTO forge_agent.coding_events(owner_id,project_alias,task_id,sequence,event_kind,payload,event_id)
                    VALUES($1,'homelab',$2,$3,$4,'{}',$5)",&[&self.owner,&self.task,&seq,&kind,&event])?;
            }
            tx.execute_count("INSERT INTO forge_agent.coding_worker_grants(worker_role,owner_id,project_alias,agent_profile,mode)
                VALUES('forge_coding_worker',$1,'homelab',$2,'plan')",&[&self.owner,&POOL])?;
            Ok(())
        }).unwrap();
        self.history = self.audit();
    }
    fn audit(&self) -> Value {
        self.admin().call_scalar("SELECT jsonb_agg(to_jsonb(e) ORDER BY sequence) FROM forge_agent.coding_events e WHERE task_id=$1",&[&self.task]).unwrap().unwrap()
    }
    fn dispatch(&self) -> DeliveryEvent {
        DeliveryEvent {
            schema_version: 1,
            event_id: self.event,
            kind: DeliveryKind::TaskDispatch {
                task_id: self.task,
                profile: POOL.into(),
            },
        }
    }
    fn watch(&mut self, slow: bool) {
        let (send, recv) = mpsc::channel();
        let watched = WatchedClaim::new(
            DelayedClaim(slow.then_some(recv)),
            BrokerAdvice(&self.advice, slow.then_some(send)),
            Duration::from_millis(50),
            3,
        )
        .unwrap();
        let result =
            TaskDeliveryConsumer::new(watched, Ack(&self.ack, 11)).consume(self.dispatch());
        self.temporary = matches!(result, Err(DeliveryError::Unavailable(_)));
        self.resolved = usize::from(matches!(
            result,
            Ok(TaskDeliveryOutcome::Resolved {
                acknowledgment: Ok(())
            })
        ));
    }
    fn alert(&mut self) {
        use forge_work::event_delivery::{OutboxRequest, OutboxResponse, TASK_STREAM};
        self.admin().execute_count("INSERT INTO forge_agent.delivery_capability_grants(worker_role,owner_id,project_alias,capability,enabled) VALUES('forge_coding_reconciler',$1,'homelab','observe',true)",&[&self.owner]).unwrap();
        let publisher = PgOutbox::new(self.config("forge_event_relay"));
        assert!(
            matches!(publisher.execute(OutboxRequest::Pending{limit:16}).unwrap(),OutboxResponse::Pending(events) if events.iter().any(|e|e.event_id==self.event))
        );
        assert_eq!(
            publisher
                .execute(OutboxRequest::Confirm {
                    event_id: self.event,
                    receipt: PublishReceipt {
                        stream: TASK_STREAM.into(),
                        sequence: 42
                    }
                })
                .unwrap(),
            OutboxResponse::Confirmed
        );
        let relay = PgDeliveryAlerts(PgOutbox::new(self.config("forge_event_relay")));
        let payload=json!({"type":"io.nats.jetstream.advisory.v1.max_deliver","id":self.event,"stream":"FORGE_TASKS","consumer":POOL,"stream_seq":42,"deliveries":8}).to_string();
        for lost in [true, false] {
            let result = record_before_ack(
                SUBJECT,
                payload.as_bytes(),
                |_| Ok(Some(self.event.to_string())),
                &relay,
                || {
                    self.advisory_acks += 1;
                    if lost {
                        Err(DeliveryError::Publisher("lost ack".into()))
                    } else {
                        Ok(())
                    }
                },
            );
            assert_eq!(result.is_err(), lost);
        }
    }
    fn visible_alerts(&self) -> i64 {
        PgSession::connect(self.config("forge_coding_reconciler")).unwrap().call_scalar(
            "SELECT count(*) FROM forge_coding_reconciler_api.task_delivery_alerts WHERE task_id=$1 AND event_id=$2",
            &[&self.task,&self.event]).unwrap().unwrap()
    }
    fn duplicate(&mut self) {
        let mut worker =
            WorkerApi::new(PgSession::connect(self.config("forge_coding_worker")).unwrap());
        let profiles = [POOL.to_owned()];
        let instance = Uuid::new_v4();
        for sequence in [11, 22] {
            let result = TaskDeliveryConsumer::new(
                PgTaskClaim::new(&mut worker, "fixture", instance, &profiles),
                Ack(&self.ack, sequence),
            )
            .consume(self.dispatch())
            .unwrap();
            self.resolved += usize::from(matches!(
                result,
                TaskDeliveryOutcome::Resolved {
                    acknowledgment: Ok(())
                }
            ));
        }
    }
}

#[test]
fn broker_advice_and_ack_order_run_without_postgres() {
    let mut lost = World {
        task: Uuid::new_v4(),
        event: Uuid::new_v4(),
        ..World::default()
    };
    lost.watch(false);
    assert!(lost.temporary && lost.ack.borrow().is_empty());
    assert_eq!(
        *lost.advice.lock().unwrap(),
        [Advice::RetryAfter(Duration::from_secs(4))]
    );
    let mut slow = World {
        task: Uuid::new_v4(),
        event: Uuid::new_v4(),
        ..World::default()
    };
    slow.watch(true);
    assert!(!slow.advice.lock().unwrap().is_empty());
    assert_eq!(*slow.ack.borrow(), [(slow.event, 11)]);
    assert_eq!(slow.resolved, 1);
}

#[test]
fn task_redelivery_bounds_and_durable_inspection() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let setup = || {
        let root = cluster.root.clone();
        move |w: &mut World, _: &[String]| {
            w.seed(&root);
            Ok(())
        }
    };
    let steps=Steps::new()
        .given("a JetStream pull consumer can issue delayed negative acknowledgments when PostgreSQL is unreachable",setup())
        .when("a proxy receives a task notification during a temporary PostgreSQL connection outage",|w,_|{w.watch(false);Ok(())})
        .then("the consumer negatively acknowledges the delivery with a bounded backoff delay rather than tight-loop redelivering",|w,_|ensure(w.temporary && *w.advice.lock().unwrap()==[Advice::RetryAfter(Duration::from_secs(4))] && w.ack.borrow().is_empty(),"expected only a bounded delayed NAK"))
        .then("the task's execution retry budget in PostgreSQL remains untouched",|w,_|ensure(w.audit()==w.history && w.admin().call_bool("SELECT NOT EXISTS(SELECT FROM forge_agent.coding_attempts WHERE task_id=$1)",&[&w.task]).unwrap(),"database work was consumed during broker redelivery"))
        .given("a consumer can send JetStream in-progress advisories while awaiting a contended database lock",setup())
        .when("PostgreSQL claim resolution takes longer than half the consumer ack_wait window",|w,_|{w.watch(true);Ok(())})
        .then("the consumer extends the broker delivery lease before ack_wait expires so another proxy cannot pull a duplicate",|w,_|ensure(w.advice.lock().unwrap().contains(&Advice::InProgress) && w.resolved==1 && *w.ack.borrow()==[(w.event,11)],"claim finished without in-progress or a single settled acknowledgment"))
        .given("Forge can monitor JetStream max-deliver advisories alongside durable task state",setup())
        .when("a malformed or contract-failing delivery exhausts its max_deliver ceiling without acknowledgment",|w,_|{w.alert();Ok(())})
        .then("the advisory handler records a durable dead-letter diagnostic and alert against the affected event",|w,_|ensure(w.advisory_acks==2 && w.visible_alerts()==1 && w.admin().call_bool("SELECT count(*)=1 FROM forge_agent.task_delivery_alerts WHERE owner_id=$1 AND event_id=$2 AND pool=$3 AND stream_sequence=42 AND deliveries=8",&[&w.owner,&w.event,&POOL]).unwrap(),"replay lost or duplicated the durable alert"))
        .then("the task never remains silently stranded in queued state without visibility",|w,_|ensure(w.audit()==w.history && w.admin().call_bool("SELECT EXISTS(SELECT FROM forge_agent.coding_tasks t JOIN forge_agent.coding_events e ON e.task_id=t.id JOIN forge_agent.task_delivery_alerts a USING(event_id) WHERE t.id=$1 AND t.status='queued')",&[&w.task]).unwrap(),"queued task cannot be traced to a durable alert"))
        .given("JetStream can assign a second sequence if the relay retries after the broker duplicate window elapses",setup())
        .when("a prolonged broker outage causes the relay to republish an event outside the deduplication window",|w,_|{w.duplicate();Ok(())})
        .then("the proxy's PostgreSQL claim check recognizes the already resolved event identity and acknowledges both sequences cleanly",|w,_|ensure(w.resolved==2 && *w.ack.borrow()==[(w.event,11),(w.event,22)] && w.audit()==w.history,"both sequences must settle once without a new task lease"))
        .given("PostgreSQL can distinguish confirmed outbox rows past their retention horizon from pending publications",setup())
        .when("the outbox maintenance job runs",|w,_|{
            w.admin().execute_count("UPDATE forge_agent.jetstream_outbox SET published_at=clock_timestamp()-interval '31 days',stream_sequence=41 WHERE event_id=$1",&[&w.event]).unwrap();
            w.pruned=OutboxRelay::new(PgOutbox::new(w.config("forge_event_relay")),NoPublish).prune_confirmed(1).unwrap();Ok(())})
        .then("old confirmed outbox rows are pruned in bounded batches while unconfirmed rows and coding_events history remain intact",|w,_|ensure(w.pruned==1 && w.audit()==w.history && w.admin().call_bool("SELECT EXISTS(SELECT FROM forge_agent.retired_dispatch WHERE event_id=$1 AND stream_sequence=41) AND NOT EXISTS(SELECT FROM forge_agent.jetstream_outbox WHERE event_id=$1) AND EXISTS(SELECT FROM forge_agent.jetstream_outbox WHERE event_id=$2 AND published_at IS NULL)",&[&w.event,&w.kept]).unwrap(),"wrong retention selection or lost audit history"));
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 5);
}

#[cfg(feature = "protected-jetstream-postgres")]
#[path = "jetstream_bounds/installed_worker.rs"]
mod installed_worker;
#[cfg(feature = "protected-jetstream-postgres")]
#[path = "../../../tests/support/jetstream_server.rs"]
mod jetstream_server;

#[path = "jetstream_bounds/branch_worker.rs"]
mod branch_worker;
