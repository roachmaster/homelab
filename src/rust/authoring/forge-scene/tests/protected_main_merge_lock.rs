//! Protected PG16 evidence for cross-publication fencing in both delivery generations.
#[path = "main_merge/confirmed.rs"]
mod confirmed;
#[path = "../../../tests/support/main_merge_pg.rs"]
mod fixture;

use fixture::Fixture;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::publication::external_delivery::{
    DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use serde_json::{json, Value};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use tokio_postgres::{AsyncMessage, Client, Config};

const FEATURE: &str = include_str!("../features/forge_pipeline_main_merge_lock.feature");
const LATE: &str = "Late results cannot release another publication's lock";

struct Notices {
    _session: Client,
    received: Receiver<(String, String)>,
}

impl Notices {
    fn subscribe(fixture: &Fixture) -> Self {
        fixture.rt.block_on(async {
            let mut config = Config::new();
            config
                .host_path(&fixture.cluster.root)
                .user("postgres")
                .dbname("forge_agent");
            let (session, mut connection) =
                forge_postgres::open_native_session(&config).await.unwrap();
            let (sent, received) = channel();
            tokio::spawn(async move {
                while let Some(Ok(message)) =
                    std::future::poll_fn(|cx| connection.poll_message(cx)).await
                {
                    if let AsyncMessage::Notification(n) = message {
                        if sent.send((n.channel().into(), n.payload().into())).is_err() {
                            break;
                        }
                    }
                }
            });
            session
                .batch_execute("LISTEN forge_coding_jobs; LISTEN fixture_delivery_barrier")
                .await
                .unwrap();
            Self {
                _session: session,
                received,
            }
        })
    }

    /// Commit a marker after all operations, then collect every preceding job notification.
    fn until_barrier(&self, fixture: &Fixture) -> Vec<String> {
        fixture.seed("SELECT pg_notify('fixture_delivery_barrier','done')");
        let mut jobs = Vec::new();
        loop {
            let (name, payload) = self.received.recv_timeout(Duration::from_secs(5)).unwrap();
            if name == "fixture_delivery_barrier" {
                assert_eq!(payload, "done");
                return jobs;
            }
            assert_eq!(name, "forge_coding_jobs");
            jobs.push(payload);
        }
    }
}

#[derive(Default)]
struct World {
    notices: Option<Notices>,
    fixture: Option<Fixture>,
    old: Option<ExternalDeliveryLease>,
    current: Option<ExternalDeliveryLease>,
    before: Value,
    errors: Vec<DeliveryStoreError>,
}

fn snapshot(f: &Fixture, id: &str) -> Value {
    const STATE: &str = "SELECT jsonb_build_object('action',to_jsonb(a),
        'outbox',(SELECT coalesce(jsonb_agg(to_jsonb(o) ORDER BY o.event_id),'[]') FROM forge_agent.jetstream_outbox o),
        'merges',(SELECT count(*) FROM forge_agent.post_merge_verifications),
        'wakeups',(SELECT count(*) FROM forge_agent.workspace_merge_wakeups))
        FROM forge_external_workflow.actions a WHERE a.action_id::text=$1";
    f.rt.block_on(async {
        let db = f.cluster.connect("postgres").await.unwrap();
        db.query_one(STATE, &[&id]).await.unwrap().get(0)
    })
}

fn arrange(world: &mut World, _: &[String]) -> Result<(), String> {
    let f = Fixture::start(&["outgoing", "current", "waiting"])
        .ok_or("required disposable PostgreSQL 16 unavailable")?;
    f.qualify_initial_head();
    let mut store = f.store.create();
    let old = store
        .claim("outgoing-owner")
        .unwrap()
        .ok_or("first owner missing")?;
    ensure(
        old.generation == 1 && old.kind == "merge",
        "first merge lease not admitted",
    )?;
    store
        .checkpoint(
            &old,
            &json!({"status":"pending","summary":"remote reply uncertain","receipt":{}}),
        )
        .unwrap();
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp()+interval '1 hour' WHERE generation=1 AND kind='merge'");
    ensure(
        store.claim("early-competitor").unwrap().is_none(),
        "uncertain merge released the lock",
    )?;
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp() WHERE generation=1 AND kind='merge'");
    let poll = store
        .claim("observer")
        .unwrap()
        .ok_or("missing reconciliation lease")?;
    ensure(
        poll.action_id == old.action_id
            && poll.request["observation_only"] == true
            && poll.token != old.token,
        "observer claimed the wrong action or generation",
    )?;
    store
        .checkpoint(
            &poll,
            &json!({"status":"main_changed","summary":"upstream confirmed absence","receipt":{}}),
        )
        .unwrap();
    let current = store
        .claim("new-owner")
        .unwrap()
        .ok_or("waiting publication not admitted")?;
    ensure(
        current.action_id != old.action_id && current.token != old.token,
        "second publication did not obtain its own lock",
    )?;
    let notices = Notices::subscribe(&f);
    f.seed("SELECT pg_notify('forge_coding_jobs','positive control')");
    ensure(
        notices.until_barrier(&f) == ["positive control"],
        "job channel did not observe committed notification",
    )?;
    world.before = snapshot(&f, &current.action_id);
    world.notices = Some(notices);
    world.fixture = Some(f);
    world.old = Some(old);
    world.current = Some(current);
    Ok(())
}

fn stale_reports(world: &mut World, _: &[String]) -> Result<(), String> {
    let mut store = world.fixture.as_ref().unwrap().store.create();
    let old = world.old.as_ref().unwrap();
    for result in [
        json!({"status":"pending","summary":"old worker retry","receipt":{}}),
        json!({"status":"main_changed","summary":"old worker terminal result","receipt":{}}),
    ] {
        world.errors.push(
            store
                .checkpoint(old, &result)
                .expect_err("retired report accepted"),
        );
    }
    world
        .errors
        .push(store.renew(old).expect_err("retired lease renewed"));
    Ok(())
}

fn still_locked(world: &mut World, _: &[String]) -> Result<(), String> {
    let f = world.fixture.as_ref().unwrap();
    let current = world.current.as_ref().unwrap();
    let expected = DeliveryStoreError::Rejected(409, "stale_delivery_lease".into());
    ensure(
        world.errors.len() == 3 && world.errors.iter().all(|e| e == &expected),
        format!("unexpected refusals: {:?}", world.errors),
    )?;
    ensure(
        snapshot(f, &current.action_id) == world.before,
        "another publication or its outbox/verification state changed",
    )?;
    ensure(
        world.notices.as_ref().unwrap().until_barrier(f).is_empty(),
        "retired generation emitted a wakeup",
    )?;
    let mut store = f.store.create();
    ensure(
        store.claim("waiting-owner").unwrap().is_none(),
        "third publication claimed the active slot",
    )?;
    ensure(
        store.renew(current).unwrap() == json!(true),
        "current owner lost its lease",
    )?;
    store.checkpoint(current, &json!({"status":"main_changed","summary":"new owner declined stale delivery","receipt":{}})).unwrap();
    let third = store
        .claim("waiting-owner")
        .unwrap()
        .ok_or("waiting publication was never eligible")?;
    ensure(
        third.kind == "merge"
            && third.action_id != current.action_id
            && third.action_id != world.old.as_ref().unwrap().action_id,
        "wrong waiting publication admitted",
    )
}

#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn retired_owner_cannot_settle_or_notify_after_another_publication_is_admitted() {
    let steps = Steps::<World>::new()
        .given("Forge can validate the active lock owner and its lease before accepting a publication result", arrange)
        .when("a previous lock holder reports an outcome after the lock has been reassigned", stale_reports)
        .then("the late report cannot release the current lock or publish a second notification", still_locked);
    assert_eq!(
        verify_scenarios(FEATURE, &steps, &[LATE])
            .unwrap()
            .scenarios,
        1
    );
}
