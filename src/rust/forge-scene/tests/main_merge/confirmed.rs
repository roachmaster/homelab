//! The installed coordinator consumes the admitted action and commits its terminal event,
//! main verification request and workspace wakeup in the same scoped transaction.
#[path = "retry.rs"]
mod retry;

use super::fixture::Fixture;
use forge_postgres::{runner_composition::create_work_service, PgConfig};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::publication::external_delivery::{
    DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use forge_work::work_config::parse_work_config;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio_postgres::Client;

const FEATURE: &str = include_str!("../../features/forge_pipeline_main_verification.feature");
const TITLE: &str = "A confirmed merge creates one verification request for the merged source";
const REVIEWED: &str = "
 INSERT INTO forge_external_workflow.tasks(owner_id,project_alias,task_id,workflow_id,role)
     SELECT owner_id,project_alias,root_task_id,workflow_id,'root' FROM forge_external_workflow.workflows;
 UPDATE forge_external_workflow.workflows SET state=jsonb_build_object(
    'candidate',jsonb_build_object('candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),
        'integration_base',repeat('b',40),'gate_manifest_sha256',repeat('e',64)),
    'verification',jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,'candidate_commit',repeat('c',40),
        'candidate_tree',repeat('d',40),'gate_manifest_sha256',repeat('e',64)));";

struct Coordinator {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Coordinator {
    fn start(f: &Fixture) -> Self {
        let config = parse_work_config(&json!({
            "owner":"fixture","allowed_projects":["homelab"],"allowed_modes":["plan","review","implement"],
            "identity_protocol":"content-v2","profiles":{
                "muse-db-primary":{"backend":"muse","model":"external-runner",
                    "resource_profile":"forge-external-db-v2","branch":"feature/muse","execution_enabled":true},
                "codex-reviewer":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10"}
            },"external_workflows":{"homelab":{"author_profile":"muse-db-primary","reviewer_profile":"codex-reviewer"}}
        })).unwrap();
        let pg = PgConfig {
            host: f.cluster.root.to_string_lossy().into_owned(),
            user: "forge_agent".into(),
            ..PgConfig::new("fixture")
        };
        let runner = create_work_service(&config, &pg).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = runner.workflow_thread.spawn(runner.service, stop.clone());
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[derive(Default)]
struct World {
    fixture: Option<Fixture>,
    lease: Option<ExternalDeliveryLease>,
    verified: Value,
    outcome: Value,
}

/// Read the durable projections together to avoid observing an intermediate transaction.
fn projections(f: &Fixture, db: &Client) -> Value {
    const STATE: &str = "
     SELECT jsonb_build_object('phase',w.phase,'enabled',w.enabled,'task_status',t.status,
        'root',t.id,'correlation',t.correlation_id,'workflow',w.workflow_id,
        'receipt',w.state->'merge_receipt','actions',(SELECT count(*) FROM forge_external_workflow.actions a
              WHERE a.workflow_id=w.workflow_id AND a.kind='merge'),
        'completed_events',(SELECT coalesce(jsonb_agg(e.correlation_id),'[]') FROM forge_agent.coding_events e
              WHERE (e.owner_id,e.project_alias,e.task_id)=(w.owner_id,w.project_alias,t.id) AND e.event_kind='completed'),
        'requests',(SELECT coalesce(jsonb_agg(to_jsonb(v)),'[]') FROM forge_agent.post_merge_verifications v
              WHERE v.workflow_id=w.workflow_id),
        'deliveries',(SELECT coalesce(jsonb_agg(to_jsonb(d)),'[]') FROM forge_agent.delivery_ledger d
              WHERE d.workflow_id=w.workflow_id),
        'wakeups',(SELECT coalesce(jsonb_agg(to_jsonb(b)),'[]') FROM forge_agent.workspace_merge_wakeups b))
       FROM forge_external_workflow.workflows w JOIN forge_agent.coding_tasks t
         ON (t.owner_id,t.project_alias,t.id)=(w.owner_id,w.project_alias,w.root_task_id) WHERE t.title='approved-publication'";
    f.rt.block_on(db.query_one(STATE, &[])).unwrap().get(0)
}

fn arrange(world: &mut World, _: &[String]) -> Result<(), String> {
    let f = Fixture::with_workflows(&["approved-publication"], REVIEWED)
        .ok_or("disposable PostgreSQL 16 required")?;
    f.qualify_initial_head();
    let db = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let mut store = f.store.create();
    let coordinator = Coordinator::start(&f);
    let deadline = Instant::now() + Duration::from_secs(10);
    let lease = loop {
        if let Some(lease) = store.claim("confirmed-source").unwrap() {
            break lease;
        }
        ensure(
            Instant::now() < deadline,
            format!("merge action not produced: {}", projections(&f, &db)),
        )?;
        thread::sleep(Duration::from_millis(40));
    };
    drop(coordinator);
    let before = projections(&f, &db);
    ensure(
        lease.kind == "merge"
            && lease.generation == 1
            && lease.project_alias == "homelab"
            && before["workflow"] == lease.workflow_id
            && before["correlation"] == lease.request["correlation_id"]
            && before["phase"] == "merging"
            && before["requests"] == json!([]),
        "invalid original merge admission",
    )?;
    world.outcome = json!({"status":"merged","summary":"Confirmed exact source","receipt":{
        "workflow_id":lease.workflow_id,"merge_commit":"c".repeat(40),"candidate_tree":"d".repeat(40),
        "expected_main":"b".repeat(40)}});
    ensure(
        store.checkpoint(&lease, &world.outcome).unwrap() == world.outcome,
        "original checkpoint missing",
    )?;
    ensure(
        projections(&f, &db)["requests"] == json!([]),
        "request appeared before coordinator consumption",
    )?;
    world.fixture = Some(f);
    world.lease = Some(lease);
    Ok(())
}

fn replay(world: &mut World, _: &[String]) -> Result<(), String> {
    let f = world.fixture.as_ref().unwrap();
    let lease = world.lease.as_ref().unwrap();
    let coordinator = Coordinator::start(f);
    let db = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let saved = projections(f, &db);
        if saved["phase"] == "completed" {
            world.verified = saved;
            break;
        }
        ensure(
            saved["phase"] == "merging" && Instant::now() < deadline,
            format!("merge was not consumed: {saved}"),
        )?;
        thread::sleep(Duration::from_millis(40));
    }
    drop(coordinator);
    let _restarted = Coordinator::start(f);
    let mut store = f.store.create();
    ensure(
        store.checkpoint(lease, &world.outcome).unwrap() == world.outcome,
        "replay lost the accepted receipt",
    )?;
    let mut conflict = world.outcome.clone();
    conflict["receipt"]["candidate_tree"] = json!("f".repeat(40));
    ensure(
        store.checkpoint(lease, &conflict)
            == Err(DeliveryStoreError::Rejected(
                409,
                "stale_delivery_lease".into(),
            )),
        "changed replay accepted",
    )?;
    ensure(
        projections(f, &db) == world.verified,
        "replayed admission changed durable projections",
    )
}

fn verify(world: &mut World, _: &[String]) -> Result<(), String> {
    let saved = &world.verified;
    let only = |key: &str| -> Result<&Value, String> {
        match saved[key].as_array().map(Vec::as_slice) {
            Some([one]) => Ok(one),
            _ => Err(format!("expected one {key}: {}", saved[key])),
        }
    };
    let v = only("requests")?;
    let d = only("deliveries")?;
    let b = only("wakeups")?;
    let lease = world.lease.as_ref().unwrap();
    ensure(
        saved["task_status"] == "completed"
            && saved["enabled"] == false
            && saved["actions"] == 1
            && saved["receipt"] == world.outcome["receipt"]
            && only("completed_events")? == &saved["correlation"],
        "terminal root state or event identity changed",
    )?;
    ensure(
        v["source_kind"] == "external"
            && v["source_action_id"] == lease.action_id
            && v["workflow_id"] == lease.workflow_id
            && v["root_task_id"] == saved["root"]
            && v["correlation_id"] == saved["correlation"]
            && v["merge_receipt"] == world.outcome
            && v["merge_commit"] == "c".repeat(40)
            && v["merge_tree"] == "d".repeat(40)
            && v["status"] == "pending",
        "main verification did not retain merged source and trace",
    )?;
    ensure(
        d["verification_id"] == v["post_merge_id"]
            && d["commit_sha"] == v["merge_commit"]
            && d["tree_sha"] == v["merge_tree"]
            && d["correlation_id"] == v["correlation_id"]
            && d["verification_status"] == "pending"
            && b["event_id"] == v["post_merge_id"]
            && b["revision"] == v["merge_commit"]
            && b["predecessor"] == world.outcome["receipt"]["expected_main"],
        "delivery ledger or workspace wakeup moved to another source",
    )
}

#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn confirmed_merge_replay_preserves_one_scoped_request_and_root_event() {
    let steps = Steps::<World>::new()
        .given(
            "Forge can durably record a merge and its post-merge verification request together",
            arrange,
        )
        .when(
            "a confirmed merge is processed again after the coordinator restarts",
            replay,
        )
        .then(
            "one main verification request exists for the actual merged commit and tree",
            verify,
        );
    assert_eq!(
        verify_scenarios(FEATURE, &steps, &[TITLE])
            .unwrap()
            .scenarios,
        1
    );
}
