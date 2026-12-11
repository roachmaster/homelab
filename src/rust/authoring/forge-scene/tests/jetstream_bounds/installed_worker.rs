//! Protected proof using the installed broker-delivery composition and two owned
//! services. Only this test's Unix socket alias and task row are interrupted.
use super::{jetstream_server::Broker, World, FEATURE, POOL};
use forge_clients::jetstream::{
    AcknowledgeClient, ConfigureRequest, JetStreamSession, PublishRequest, PullClient, PullRequest,
    SystemJetStream, Topology, TASK_STREAM,
};
use forge_core::io_client::IoClient;
use forge_postgres::{
    boot::DatabaseSessionFactory,
    jetstream_worker::WorkerDelivery,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::event_delivery::consumer::TaskDeliveryOutcome;
use std::{
    os::unix::fs::symlink,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Services {
    world: World,
    db: DisposablePostgresCluster,
    broker: Broker,
    publisher: JetStreamSession,
    rival: JetStreamSession,
    worker: WorkerDelivery,
    instance: String,
    worker_config: PgConfig,
    ack_window: Duration,
}
impl Services {
    fn start(wrong_owner: bool) -> Self {
        assert_eq!(
            std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref(),
            Ok("1")
        );
        assert!(
            pg16_available(),
            "protected worker requires disposable PostgreSQL 16"
        );
        let db = DisposablePostgresCluster::start().unwrap();
        let mut world = World::default();
        world.seed_events(&db.root, !wrong_owner);
        let mut broker = Broker::start();
        let endpoint = broker.endpoint();
        SystemJetStream
            .execute(ConfigureRequest {
                endpoint: endpoint.clone(),
                credentials: broker.credentials("admin"),
                topology: Topology {
                    guardian_streams: false,
                    task_max_bytes: 8 << 20,
                    task_max_deliver: Some(if wrong_owner { 2 } else { 4 }),
                    task_max_age: Duration::from_secs(600),
                    release_max_bytes: 8 << 20,
                    release_max_age: Duration::from_secs(600),
                    task_pools: vec![POOL.into()],
                    retire_empty_task_consumers: vec![],
                    release_consumers: vec!["portal".into()],
                    workspace_consumers: vec![],
                },
            })
            .unwrap();
        let connect = |user: &str, inbox: &str| {
            JetStreamSession::connect(&endpoint, broker.credentials(user), inbox).unwrap()
        };
        let publisher = connect("publisher", "_INBOX.FORGE.PUBLISHER");
        let rival = connect("worker", "_INBOX.FORGE.WORKER");
        let subscriber = connect("worker", "_INBOX.FORGE.WORKER");
        // Discover the real consumer window with a separately acknowledged sentinel.
        publisher
            .execute(PublishRequest {
                stream: TASK_STREAM.into(),
                subject: world.dispatch().subject(),
                message_id: Uuid::new_v4().to_string(),
                payload: b"fixture sentinel".to_vec(),
            })
            .unwrap();
        let sample = PullClient(&rival).execute(request()).unwrap().unwrap();
        let ack_window = sample.ack_wait();
        assert!(ack_window > Duration::from_secs(2) && ack_window <= Duration::from_secs(60));
        AcknowledgeClient {
            session: &rival,
            delivery: &sample,
        }
        .execute(())
        .unwrap();
        let socket_alias = db.root.join("worker");
        let mut config = world.config("forge_coding_worker");
        if wrong_owner {
            config.owner = "foreign-owner".into();
        }
        config.host = socket_alias.display().to_string();
        config.statement_timeout = ack_window * 3;
        let worker =
            WorkerDelivery::with_sessions(subscriber, DatabaseSessionFactory::new(config.clone()));
        Self {
            world,
            db,
            broker,
            publisher,
            rival,
            worker,
            instance: Uuid::new_v4().to_string(),
            worker_config: config,
            ack_window,
        }
    }
    fn connect_socket(&self) {
        symlink(&self.db.root, &self.worker_config.host).unwrap();
    }
    fn publish(&self) -> u64 {
        let event = self.world.dispatch();
        self.publisher
            .execute(PublishRequest {
                stream: TASK_STREAM.into(),
                subject: event.subject(),
                message_id: event.event_id.to_string(),
                payload: event.to_payload().unwrap(),
            })
            .unwrap()
            .sequence
    }
    fn resolved(&mut self) -> Result<bool, String> {
        self.worker
            .consume_next("fixture", &self.instance, &[POOL.into()])
            .map(|v| {
                matches!(
                    v,
                    Some(TaskDeliveryOutcome::Resolved {
                        acknowledgment: Ok(())
                    })
                )
            })
            .map_err(|e| e.to_string())
    }
    fn attempts(&self) -> i64 {
        self.world
            .admin()
            .call_scalar(
                "SELECT count(*) FROM forge_agent.coding_attempts WHERE task_id=$1",
                &[&self.world.task],
            )
            .unwrap()
            .unwrap()
    }
}
fn request() -> PullRequest {
    PullRequest {
        stream: TASK_STREAM,
        consumer: POOL.into(),
        wait: Duration::from_millis(150),
    }
}
#[derive(Default)]
struct Proof {
    services: Option<Services>,
    withheld: bool,
    recovered: bool,
    before: i64,
    after: i64,
    window_observed: bool,
}
impl Proof {
    fn start(&mut self) {
        self.services = Some(Services::start(false));
    }
    fn outage(&mut self) -> Result<(), String> {
        let s = self.services.as_mut().unwrap();
        self.before = s.attempts();
        s.publish();
        ensure(
            s.resolved().is_err(),
            "disconnected worker returned success",
        )?;
        self.withheld = PullClient(&s.rival).execute(request()).unwrap().is_none();
        s.connect_socket();
        // A second delivery is required: a poll that sees an empty stream also
        // returns None. Watch its actual count before handing it back immediately.
        let deadline = Instant::now() + Duration::from_secs(5);
        let retry = loop {
            if let Some(delivery) = PullClient(&s.rival).execute(request()).unwrap() {
                break delivery;
            }
            if Instant::now() > deadline {
                return Err("delivery was never retried after database recovery".into());
            }
        };
        ensure(
            retry.delivery_count().unwrap() == 2
                && retry.payload() == s.world.dispatch().to_payload().unwrap(),
            "different message or retry count",
        )?;
        AcknowledgeClient {
            session: &s.rival,
            delivery: &retry,
        }
        .retry_after(Duration::from_millis(10))
        .unwrap();
        // Make a successful delivery distinguishable from an empty pull.
        self.recovered =
            s.resolved()? && PullClient(&s.rival).execute(request()).unwrap().is_none();
        self.after = s.attempts();
        Ok(())
    }
    fn contended(&mut self) -> Result<(), String> {
        let s = self.services.as_mut().unwrap();
        s.connect_socket();
        self.before = s.attempts();
        s.publish();

        let mut observer = s.world.admin();
        let mut locker = s.world.admin();
        let rival = &s.rival;
        let window = s.ack_window;
        let worker = &mut s.worker;
        let instance = &s.instance;
        let (start, wait) = mpsc::channel();
        self.window_observed = thread::scope(|scope| {
            let claim = scope.spawn(move || {
                wait.recv().unwrap();
                worker.consume_next("fixture", instance, &[POOL.into()])
            });
            let mut withheld = false;
            locker.in_tx(|tx|{
                // A row lock is skipped by the installed worker's SKIP LOCKED query.
                    // The protected fixture holds a conflicting relation lock instead.
                    tx.execute_count("LOCK TABLE forge_agent.coding_tasks IN ACCESS EXCLUSIVE MODE",&[])?;
                start.send(()).unwrap();let deadline=Instant::now()+Duration::from_secs(6);
                while !observer.call_bool("SELECT EXISTS(SELECT FROM pg_stat_activity WHERE usename='forge_coding_worker' AND wait_event_type='Lock' AND query LIKE '%claim_dispatch%')",&[])?{
                    assert!(Instant::now()<deadline,"worker never reached the real database lock");thread::sleep(Duration::from_millis(25));
                }
                thread::sleep(window+Duration::from_millis(300));
                withheld=PullClient(rival).execute(request()).unwrap().is_none();
                Ok(())
            }).unwrap();
            self.recovered = matches!(
                claim.join().unwrap(),
                Ok(Some(TaskDeliveryOutcome::Resolved {
                    acknowledgment: Ok(())
                }))
            );
            withheld
        });
        self.after = s.attempts();
        Ok(())
    }
}
#[test]
#[ignore = "protected main requires a private PostgreSQL 16 cluster and a disposable nats-server"]
fn registered_worker_redelivers_and_renews_against_a_real_broker_and_database() {
    let steps=Steps::<Proof>::new()
        .given("a JetStream pull consumer can issue delayed negative acknowledgments when PostgreSQL is unreachable",|w,_|{w.start();Ok(())})
        .when("a proxy receives a task notification during a temporary PostgreSQL connection outage",|w,_|w.outage())
        .then("the consumer negatively acknowledges the delivery with a bounded backoff delay rather than tight-loop redelivering",|w,_|ensure(w.withheld&&w.recovered,"missing bounded retry or failed recovery"))
        .then("the task's execution retry budget in PostgreSQL remains untouched",|w,_|ensure(w.before==0&&w.after==0&&w.services.as_ref().unwrap().world.audit()==w.services.as_ref().unwrap().world.history,"database attempts or audit changed"))
        .given("a consumer can send JetStream in-progress advisories while awaiting a contended database lock",|w,_|{w.start();Ok(())})
        .when("PostgreSQL claim resolution takes longer than half the consumer ack_wait window",|w,_|w.contended())
        .then("the consumer extends the broker delivery lease before ack_wait expires so another proxy cannot pull a duplicate",|w,_|ensure(w.window_observed&&w.recovered&&w.before==w.after,"another consumer obtained the locked task or the claim never completed"));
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

/// Lose the receipt after the real broker accepted the row. The normal relay
/// must leave it pending until a later turn receives an actual acknowledgment.
struct LoseAck<'a> {
    publisher: forge_postgres::boot::jetstream_relay::Publisher<'a>,
    expected: Uuid,
    sequence: &'a std::cell::Cell<u64>,
}
impl IoClient for LoseAck<'_> {
    type Request = forge_work::event_delivery::DeliveryEvent;
    type Response = forge_work::event_delivery::PublishReceipt;
    type Error = forge_work::event_delivery::DeliveryError;
    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        assert_eq!(event.event_id, self.expected);
        self.sequence.set(self.publisher.execute(event)?.sequence);
        Err(Self::Error::Publisher(
            "lost publisher acknowledgment".into(),
        ))
    }
}
#[derive(Default)]
struct Duplicate {
    services: Option<Services>,
    first: u64,
    second: u64,
    resolved: usize,
    attempts: i64,
}
#[test]
#[ignore = "protected main requires a real broker duplicate window and disposable PostgreSQL 16"]
fn post_window_sequences_acknowledge_the_same_committed_event() {
    use forge_postgres::{boot::jetstream_relay::Publisher, jetstream_outbox::PgOutbox};
    use forge_work::event_delivery::OutboxRelay;
    let steps=Steps::<Duplicate>::new()
        .given("JetStream can assign a second sequence if the relay retries after the broker duplicate window elapses",|w,_|{
            let s=Services::start(false);s.connect_socket();
            let original=std::cell::Cell::new(0);
            let loss=LoseAck{publisher:Publisher(&s.publisher),expected:s.world.event,sequence:&original};
            let relay=OutboxRelay::new(PgOutbox::new(s.world.config("forge_event_relay")),loss);
            ensure(relay.run_once(1).is_err(),"lost publication response was confirmed")?;
            w.first=original.get();
            ensure(w.first>0&&s.publish()==w.first&&s.world.admin().call_bool("SELECT published_at IS NULL AND reserved_by IS NOT NULL FROM forge_agent.jetstream_outbox WHERE event_id=$1",&[&s.world.event]).unwrap(),"original row was not pending or broker did not deduplicate the immediate retry")?;
            w.services=Some(s);Ok(())
        })
        .when("a prolonged broker outage causes the relay to republish an event outside the deduplication window",|w,_|{
            let s=w.services.as_mut().unwrap();s.broker.pause();
            // Both the broker's default 120 s duplicate window and the outbox 120 s
            // reservation elapse while the private file-backed broker is stopped.
            thread::sleep(Duration::from_secs(125));
            s.broker.resume();let endpoint=s.broker.endpoint();
            let connect=|user:&str,inbox:&str|JetStreamSession::connect(&endpoint,s.broker.credentials(user),inbox).unwrap();
            s.publisher=connect("publisher","_INBOX.FORGE.PUBLISHER");s.rival=connect("worker","_INBOX.FORGE.WORKER");
            s.worker=WorkerDelivery::with_sessions(connect("worker","_INBOX.FORGE.WORKER"),DatabaseSessionFactory::new(s.worker_config.clone()));
            let relay=OutboxRelay::new(PgOutbox::new(s.world.config("forge_event_relay")),Publisher(&s.publisher));
            ensure(relay.run_once(1).unwrap()==1,"replacement relay did not confirm the original row")?;
            let sequence:i64=s.world.admin().call_scalar("SELECT stream_sequence FROM forge_agent.jetstream_outbox WHERE event_id=$1 AND published_at IS NOT NULL",&[&s.world.event]).unwrap().unwrap();
            w.second=sequence.try_into().map_err(|_|"invalid broker sequence")?;
            for _ in 0..2{w.resolved+=usize::from(s.resolved()?);}
            w.attempts=s.attempts();Ok(())
        })
        .then("the proxy's PostgreSQL claim check recognizes the already resolved event identity and acknowledges both sequences cleanly",|w,_|{
            let s=w.services.as_ref().unwrap();ensure(w.first<w.second&&w.resolved==2&&w.attempts==0&&s.world.history==s.world.audit()&&PullClient(&s.rival).execute(request()).unwrap().is_none(),"duplicate event created work or left a broker sequence unresolved")
        });
    verify_scenarios(
        FEATURE,
        &steps,
        &["Post-duplicate-window relay retries still settle idempotently at the consumer"],
    )
    .unwrap();
}

#[derive(Default)]
struct Exhaustion {
    services: Option<Services>,
    refusals: usize,
    alerts: i64,
    sequence: i64,
}
#[test]
#[ignore = "protected main requires real max-deliver advisories and disposable PostgreSQL 16"]
fn exhausted_delivery_reaches_the_installed_relay_diagnostic() {
    use forge_postgres::{
        boot::jetstream_relay::{consume_advisory, Publisher},
        jetstream_outbox::{PgDeliveryAlerts, PgOutbox},
    };
    use forge_work::event_delivery::OutboxRelay;
    let steps=Steps::<Exhaustion>::new()
        .given("Forge can monitor JetStream max-deliver advisories alongside durable task state",|w,_|{
            let s=Services::start(true);s.connect_socket();
            let relay=OutboxRelay::new(PgOutbox::new(s.world.config("forge_event_relay")),Publisher(&s.publisher));
            ensure(relay.run_once(16).unwrap()==1,"missing committed outbox publication")?;
            w.sequence=s.world.admin().call_scalar("SELECT stream_sequence FROM forge_agent.jetstream_outbox WHERE event_id=$1 AND published_at IS NOT NULL",&[&s.world.event]).unwrap().unwrap();
            w.services=Some(s);Ok(())
        })
        .when("a malformed or contract-failing delivery exhausts its max_deliver ceiling without acknowledgment",|w,_|{
            let s=w.services.as_mut().unwrap();let alerts=PgDeliveryAlerts(PgOutbox::new(s.world.config("forge_event_relay")));
            let deadline=Instant::now()+s.ack_window*3+Duration::from_secs(6);
            while Instant::now()<deadline{
                if s.resolved().is_err(){w.refusals+=1;}
                consume_advisory(&s.publisher,&alerts).map_err(|e|e.to_string())?;
                w.alerts=s.world.admin().call_scalar("SELECT count(*) FROM forge_agent.task_delivery_alerts WHERE owner_id=$1 AND event_id=$2 AND stream_sequence=$3 AND deliveries=2 AND pool=$4", &[&s.world.owner,&s.world.event,&w.sequence,&POOL]).unwrap().unwrap();
                if w.alerts==1 {break}
            }Ok(())
        })
        .then("the advisory handler records a durable dead-letter diagnostic and alert against the affected event",|w,_|ensure(w.refusals==2&&w.alerts==1&&w.sequence>0,"missing scoped diagnostic or wrong max-deliver count"))
        .then("the task never remains silently stranded in queued state without visibility",|w,_|{
            let s=w.services.as_ref().unwrap();ensure(s.attempts()==0&&s.world.history==s.world.audit()&&s.world.admin().call_bool("SELECT EXISTS(SELECT FROM forge_agent.coding_tasks t JOIN forge_agent.coding_events e ON (e.owner_id,e.project_alias,e.task_id)=(t.owner_id,t.project_alias,t.id) JOIN forge_agent.task_delivery_alerts a ON a.event_id=e.event_id WHERE t.id=$1 AND t.status='queued' AND a.event_id=$2)",&[&s.world.task,&s.world.event]).unwrap(),"queued task lost its diagnostic or execution budget")
        });
    verify_scenarios(
        FEATURE,
        &steps,
        &["Exhausting max_deliver escalates a poison notification into durable inspection"],
    )
    .unwrap();
}
