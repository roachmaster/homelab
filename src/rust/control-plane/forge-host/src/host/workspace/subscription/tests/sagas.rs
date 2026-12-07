//! Workspace notifications through the installed subscriber, actual local socket,
//! registered proxy, and durable Job admission. Only PostgreSQL and the broker
//! acknowledgment transport are substituted.
use super::acknowledge::hint;
use crate::workspace_subscription::deliver;
use crate::workspace_supervisor::tests::{grok_assignment, PendingJobs};
use crate::workspace_wake::{CoordinatorHealth, Request};
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_postgres::{
    boot::{installed_workspace_proxy_with, register_workspace_store_with},
    io_client::workspace_fixture::WorkspaceDatabase,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::event_delivery::WORKSPACE_SUBJECT;
use forge_work::worker::workspace_sync::Target;
use serde_json::{json, Value};
use std::{
    os::unix::{fs::DirBuilderExt, net::UnixListener},
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const BROKER: &str =
    include_str!("../../../../../../../runtime/forge-work/features/workspace_sync.feature");
const WORKER: &str =
    include_str!("../../../../../../../runtime/forge-work/worker/features/workspace_sync.feature");
const NEW_TARGET: &str = "WS-02 Newer merge overtakes delayed wakeups";
const BUSY: &str = "WS-03 Feature work checkpoints before sync";
const RETRY: &str = "WS-07 Infrastructure failures retry";
const DISCOVER: &str = "WS-01 Confirmed merge survives broker outage";
const FEATURE_LEASE: &str = "86408495-521b-447a-9bf6-0965012bc832";

struct Decision {
    delay: Option<Duration>,
    state: Value,
    jobs: Vec<Value>,
}

struct World {
    db: Arc<WorkspaceDatabase>,
    hint: Vec<u8>,
    replies: Vec<Decision>,
    launches: Vec<(usize, Value, Value)>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            db: Arc::new(WorkspaceDatabase::assigned(grok_assignment())),
            hint: Vec::new(),
            replies: Vec::new(),
            launches: Vec::new(),
        }
    }
}

impl World {
    fn desired(&self, sequence: u64, hex: &str) {
        self.db.desire(Target {
            sequence,
            revision: hex.repeat(40),
        });
    }

    fn connect<T>(&self, call: impl FnOnce(&Path) -> T) -> T {
        let assigned = grok_assignment();
        let holder = assigned.coordinator_id().unwrap();
        let proxy = installed_workspace_proxy_with(assigned, holder, self.db.clone()).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "forge-wake-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = dir.join("turn");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let result = thread::scope(|scope| {
            let handler = scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            return CoordinatorHealth::default().handle(stream, &proxy).unwrap()
                        }
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(1))
                        }
                        Err(err) => panic!("coordinator received no turn: {err}"),
                    }
                }
            });
            let reply = call(&path);
            handler.join().unwrap();
            reply
        });
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        result
    }

    fn snapshot(&self, delay: Option<Duration>) -> Decision {
        Decision {
            delay,
            state: self.db.committed_state().expect("missing persisted ledger"),
            jobs: self.db.orders().into_values().collect(),
        }
    }

    fn broker_turn(&mut self) -> Result<(), String> {
        // The snapshot is taken at the actual ACK/NAK boundary in the receiver.
        let (receipt, reply) = self.connect(|socket| {
            let mut observed = None;
            let receipt = deliver(WORKSPACE_SUBJECT, &self.hint, socket, |delay| {
                observed = Some(self.snapshot(delay));
                Ok(())
            });
            (receipt, observed)
        });
        receipt?;
        self.replies
            .push(reply.ok_or("subscriber did not settle the message")?);
        Ok(())
    }

    fn poll(&mut self) -> Result<(), String> {
        ensure(
            self.connect(|socket| Request::Turn.send(socket).unwrap()),
            "startup/reconnect observation refused",
        )?;
        self.replies.push(self.snapshot(None));
        Ok(())
    }

    fn feature_owns_claim(&self) -> Result<(), String> {
        let assigned = grok_assignment();
        let factory = register_workspace_store_with(
            assigned.clone(),
            assigned.coordinator_id()?,
            self.db.clone(),
        )?;
        let registry = Registry::new()
            .register(factory)
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;
        ensure(
            registry
                .into_factories()
                .1
                .create()
                .unwrap()
                .acquire_feature(FEATURE_LEASE.parse().unwrap())?,
            "fixture feature writer refused",
        )
    }

    fn old_hint(&mut self) {
        self.desired(1, "a");
        self.hint = hint("homelab");
        self.desired(2, "b");
    }

    fn replay(&mut self) -> Result<(), String> {
        let cluster = PendingJobs::default();
        for _ in 0..2 {
            self.broker_turn()?;
            self.launches.push(cluster.observe(self.db.clone()));
        }
        Ok(())
    }

    fn fresh_intents(&self) -> Result<(), String> {
        ensure(
            self.replies.len() == 2
                && self.replies.iter().all(|reply| {
                    reply.delay.is_none()
                        && reply.state["desired"] == json!({"sequence":2,"revision":"b".repeat(40)})
                        && reply.jobs.len() == 1
                        && reply.jobs[0]["assignment"] == json!(grok_assignment())
                        && reply.jobs[0]["main"] == "b".repeat(40)
                        && reply.jobs[0]["lease"] == reply.state["writer"]["Sync"]["lease"]
                }),
            "delayed hint selected a superseded revision or settled before durable admission",
        )?;
        ensure(
            self.launches.len() == 2 && self.launches[0] == self.launches[1],
            "duplicate hint changed the actual Job or its projected grant",
        )?;
        let (creations, job, grant) = &self.launches[0];
        let assigned = grok_assignment();
        let volume = job["spec"]["template"]["spec"]["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|volume| volume["name"] == "workspace")
            .ok_or("Job has no workspace volume")?;
        ensure(
            *creations == 1
                && grant["assignment"] == json!(assigned)
                && grant["main"] == "b".repeat(40)
                && grant["lease"] == self.replies[0].jobs[0]["lease"]
                && grant["job_uid"] == job["metadata"]["uid"]
                && volume["persistentVolumeClaim"]["claimName"] == assigned.claim,
            "admitted lease, namespace, claim or main did not reach the single launched writer",
        )?;
        ensure(
            self.replies[0].jobs == self.replies[1].jobs,
            "replay or coordinator restart replaced the admitted writer",
        )
    }

    fn fail_fetch(&mut self) -> Result<(), String> {
        self.poll()?;
        let orders = self.db.orders();
        let (lease, _) = orders.first_key_value().ok_or("missing sync order")?;
        let job = "ef9990ba-a143-4807-9fa3-c8c0302bc601";
        let uid = "ef9990ba-a143-4807-9fa3-c8c0302bc602";
        let report = json!({"status":"retry","reason":"origin fetch unavailable"});
        self.db.observe(*lease,json!({"job_uid":job,"pod_uid":uid,"result":{"outcome":report,"pod":{
            "apiVersion":"v1","kind":"Pod","metadata":{"uid":uid,"namespace":grok_assignment().namespace,"ownerReferences":[{"kind":"Job","apiVersion":"batch/v1","controller":true,"uid":job}]},
            "spec":{"containers":[{"name":"writer"}]},"status":{"phase":"Succeeded","containerStatuses":[{"name":"writer","state":{"terminated":{"message":report.to_string(),"exitCode":0,"finishedAt":"2026-12-04T20:00:00Z"}}}]}
        }}}));
        self.broker_turn()?;
        // Re-enter the installed polling path. The next attempt has a fresh lease.
        self.poll()
    }

    fn retried(&self) -> Result<(), String> {
        ensure(
            self.replies.len() == 3,
            "expected first admission, settlement and retry",
        )?;
        let settle = &self.replies[1];
        let last = &settle.state["last_sync"];
        ensure(
            settle.delay.is_none()
                && settle.state["writer"].is_null()
                && settle.state["repair"].is_null()
                && settle.state["failures"] == 1
                && last["result"] == json!({"Retry":{"reason":"origin fetch unavailable"}})
                && last["settlement"] == "RetryScheduled"
                && settle.jobs.len() == 1
                && settle.jobs[0]["lease"] == last["attempt"]["lease"],
            "broker acknowledged without a durable operational retry for the stopped writer",
        )?;
        let next = &self.replies[2];
        ensure(
            next.jobs.len() == 2
                && next
                    .jobs
                    .iter()
                    .all(|job| job["kind"] == "Sync" && job["main"] == "a".repeat(40))
                && next.jobs[0]["lease"] != next.jobs[1]["lease"]
                && next.state["repair"].is_null(),
            "retry started repair or reused the stopped writer's lease",
        )
    }
}

fn pending(w: &mut World, _: &[String]) -> Result<(), String> {
    w.desired(1, "a");
    w.hint = hint("homelab");
    Ok(())
}

fn prepare_old_hint(world: &mut World, _: &[String]) -> Result<(), String> {
    world.old_hint();
    Ok(())
}

fn defer_feature(world: &mut World, _: &[String]) -> Result<(), String> {
    let ack = &world.replies[0];
    ensure(
        ack.delay.is_none()
            && ack.state["desired"] == json!({"sequence":1, "revision":"a".repeat(40)})
            && ack.jobs.is_empty(),
        "ACK lost the pending target or started a second writer",
    )
}

fn check_initial_job(world: &mut World, _: &[String]) -> Result<(), String> {
    let receipt = &world.replies[0];
    ensure(
        receipt.jobs.len() == 1
            && receipt.jobs[0]["assignment"] == json!(grok_assignment())
            && receipt.jobs[0]["main"] == "a".repeat(40)
            && receipt.jobs[0]["lease"] == receipt.state["writer"]["Sync"]["lease"],
        "poll failed to admit the assigned workspace",
    )
}

#[test]
fn broker_delivery_respects_the_latest_target_feature_writer_and_committed_retry() {
    let steps = Steps::<World>::new()
        .given("a proxy can resolve its desired revision from durable state", prepare_old_hint)
        .when("JetStream delivers a superseded wakeup twice after a newer merge", |w, _| w.replay())
        .then("the proxy reconciles the current desired revision and may acknowledge either delivery after durable acceptance", |w, _| w.fresh_intents())
        .then("neither delivery creates a second sync Job for the same active workspace lease", |w, _| {
            ensure(w.db.orders().len() == 1, "expected exactly one registered writer")
        })
        .given("a proxy can record a pending wakeup while feature work holds the PVC", |w, args| {
            w.feature_owns_claim()?;
            pending(w, args)
        })
        .when("the broker delivers the sync notification during feature work", |w, _| w.broker_turn())
        .then("the proxy acknowledges after durable deferral or leaves the delivery available for retry", defer_feature)
        .then("broker delivery changes no workspace write authority", |w, _| {
            ensure(w.replies[0].state["writer"] == json!({"Feature":{"lease":FEATURE_LEASE}}), "existing feature lease replaced")
        })
        .given("the proxy can resume sync after an operational failure", pending)
        .when("a fetched wakeup encounters a failed fetch or unavailable Pod", |w, _| w.fail_fetch())
        .then("the proxy records a durable retry before acknowledging or leaves the wakeup available for redelivery", |w, _| w.retried())
        .then("no repair notification is published for that failure", |w, _| {
            ensure(w.replies.iter().all(|r| r.state["repair"].is_null() && r.jobs.iter().all(|j| j["repair"].is_null())), "unexpected repair dispatch")
        });
    assert_eq!(
        verify_scenarios(BROKER, &steps, &[NEW_TARGET, BUSY, RETRY])
            .unwrap()
            .scenarios,
        3
    );
}

#[test]
fn proxy_discovers_unannounced_work_and_checks_delayed_and_failed_jobs() {
    let steps = Steps::<World>::new()
        .given("the proxy can read its assigned desired revision from PostgreSQL", pending)
        .when("the proxy starts or reconnects before a wakeup arrives", |w, _| w.poll())
        .then("the proxy queries desired state and requests a sync lease for its assigned workspace", check_initial_job)
        .given("the proxy can reconcile a wakeup with the latest desired state", prepare_old_hint)
        .when("JetStream delivers the older notification twice after the newer merge", |w, _| w.replay())
        .then("the proxy fetches the current target and starts at most one Job for that workspace and active lease", |w, _| w.fresh_intents())
        .given("the proxy can classify a failed fetch or unavailable sync Pod", pending)
        .when("the attempt fails before Git reports a conflict", |w, _| w.fail_fetch())
        .then("the proxy records an operational failure and uses retry without invoking the agent CLI", |w, _| w.retried());
    assert_eq!(
        verify_scenarios(WORKER, &steps, &[DISCOVER, NEW_TARGET, RETRY])
            .unwrap()
            .scenarios,
        3
    );
}
