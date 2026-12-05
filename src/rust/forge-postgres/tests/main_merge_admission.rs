//! Protected PostgreSQL 16 tests of the installed merge claimant and project hold.
#![cfg(feature = "test-support")]

use forge_postgres::{
    external_delivery_adapter::PgExternalDeliveryStoreFactory,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_work_publication::external_delivery::ExternalDeliveryStorePort;
use serde_json::json;
use std::sync::Barrier;

const SEED: &str = r#"
INSERT INTO forge_external_workflow.delivery_grants(worker_role,owner_id,project_alias,enabled)
VALUES('forge_coding_reconciler','fixture','homelab',true);
INSERT INTO forge_external_agent.scope_grants(external_role,owner_id,project_alias,profile_alias,enabled)
VALUES('forge_agent','fixture','homelab','muse-db-primary',true);
INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,
 mode,agent_profile,title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
SELECT 'fixture','homelab',gen_random_uuid(),name,repeat('a',64),repeat('b',40),'plan','muse-db-primary',
 name,'Fixture prompt','Fixture acceptance',jsonb_build_object('version',2,'backend','muse','model',
 'external-runner','resource_profile','forge-external-db-v1','mode','plan','generation_token_limit',
 NULL,'policy_digest',repeat('a',64)),repeat('a',64),'queued',1,false FROM unnest(ARRAY['first','second']) AS tasks(name);
INSERT INTO forge_external_workflow.workflows(owner_id,project_alias,root_task_id,active_task_id,author_profile,
 reviewer_profile,policy_digest,snapshot,phase)
SELECT owner_id,project_alias,id,id,agent_profile,'codex-reviewer',repeat('a',64),'{}','merging'
 FROM forge_agent.coding_tasks WHERE owner_id='fixture';
INSERT INTO forge_external_workflow.actions(workflow_id,owner_id,project_alias,workflow_revision,kind,source_key,intent)
SELECT w.workflow_id,w.owner_id,w.project_alias,w.revision,'merge',t.title,jsonb_build_object('fixture',t.title,
 'candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),'integration_base',repeat('b',40))
 FROM forge_external_workflow.workflows w JOIN forge_agent.coding_tasks t ON t.id=w.root_task_id;
"#;

struct Fixture {
    store: PgExternalDeliveryStoreFactory,
    rt: tokio::runtime::Runtime,
    cluster: DisposablePostgresCluster,
}
impl Fixture {
    fn start() -> Option<Self> {
        if !pg16_available() {
            return None;
        }
        let cluster = DisposablePostgresCluster::start().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let connection = rt.block_on(cluster.connect("postgres")).unwrap();
        rt.block_on(connection.batch_execute(SEED)).unwrap();
        let pg = PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("fixture")
        };
        Some(Self {
            store: PgExternalDeliveryStoreFactory::new(pg, "fixture").unwrap(),
            rt,
            cluster,
        })
    }
    /// Initial enrollment is intentionally insufficient. Seed a protected passing receipt
    /// and submit its candidate through the same scoped observer as the installed worker.
    fn qualify_initial_head(&self) {
        use forge_work_publication::delivery_stores::{
            DeliveryStorePort, ObservedReleaseCandidate,
        };
        self.seed("INSERT INTO forge_agent.delivery_projects(owner_id,project_alias,repository)
            VALUES('fixture','homelab','fixture/homelab');
            INSERT INTO forge_agent.delivery_capability_grants VALUES('forge_coding_reconciler','fixture','homelab','observe',true);
            INSERT INTO forge_agent.post_merge_verification_grants VALUES('forge_coding_reconciler','fixture','homelab',true)");
        let mut store = self.store.create();
        assert!(store.claim("before-first-observation").unwrap().is_none());
        let db = forge_postgres::delivery_workers_adapter::PgDeliveryWorkers::new(PgConfig {
            host: self.cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("fixture")
        });
        let head = "b".repeat(40);
        let tree = "d".repeat(40);
        let observed = db
            .delivery_observe("homelab", "fixture/homelab", &head, &tree, None)
            .unwrap();
        assert!(store.claim("first-baseline-pending").unwrap().is_none());
        self.seed("UPDATE forge_agent.delivery_ledger SET verification_status='passed',verification_receipt=
            jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,'candidate_commit',commit_sha,'candidate_tree',tree_sha)");
        assert!(store
            .claim("first-baseline-without-candidate")
            .unwrap()
            .is_none());
        assert!(db
            .record_release_candidate(ObservedReleaseCandidate {
                verification: uuid::Uuid::parse_str(observed["verification_id"].as_str().unwrap())
                    .unwrap(),
                project: "homelab",
                repository: "fixture/homelab",
                commit: &head,
                tree: &tree,
                release_baseline: None
            })
            .unwrap());
    }

    fn seed(&self, sql: &str) {
        let connection = self.rt.block_on(self.cluster.connect("postgres")).unwrap();
        self.rt.block_on(connection.batch_execute(sql)).unwrap();
    }
}

#[test]
fn native_reconciliation_and_concurrent_external_claims_share_the_project_reservation() {
    let Some(f) = Fixture::start() else { return };
    f.qualify_initial_head();
    f.seed(r#"INSERT INTO forge_agent.coding_workflows(owner_id,project_alias,root_task_id,policy_digest,snapshot,phase)
        SELECT owner_id,project_alias,id,repeat('a',64),'{}','merging' FROM forge_agent.coding_tasks WHERE title='first';
        INSERT INTO forge_agent.coding_workflow_actions(workflow_id,owner_id,project_alias,kind,source_key,status)
        SELECT workflow_id,owner_id,project_alias,'merge','native-uncertain','needs_reconcile' FROM forge_agent.coding_workflows;
        INSERT INTO forge_external_workflow.actions(workflow_id,owner_id,project_alias,workflow_revision,kind,source_key,intent)
        SELECT workflow_id,owner_id,project_alias,revision,'cancel','independent','{}' FROM forge_external_workflow.workflows LIMIT 1;"#);
    let mut store = f.store.create();
    let cancel = store.claim("worker").unwrap().unwrap();
    assert_eq!(cancel.kind, "cancel");
    store
        .checkpoint(
            &cancel,
            &json!({"status":"cancelled","summary":"stopped","receipt":{}}),
        )
        .unwrap();
    assert!(store.claim("worker").unwrap().is_none());
    f.seed("UPDATE forge_agent.coding_workflow_actions SET status='cancelled' WHERE source_key='native-uncertain'");
    let barrier = Barrier::new(2);
    let compete =
        |mut store: forge_postgres::external_delivery_adapter::PgExternalDeliveryStore, label| {
            barrier.wait();
            store.claim(label).unwrap()
        };
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| compete(f.store.create(), "worker-a"));
        let b = s.spawn(|| compete(f.store.create(), "worker-b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.is_some(), b.is_some());
    let lease = a.or(b).unwrap();
    assert_eq!(lease.generation, 1);
    assert!(store.claim("third").unwrap().is_none());
    store
        .checkpoint(
            &lease,
            &json!({"status":"pending","summary":"remote response uncertain","receipt":{}}),
        )
        .unwrap();
    assert!(store.claim("third").unwrap().is_none());
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp() WHERE generation=1 AND kind='merge'");
    let observed = store.claim("replacement").unwrap().unwrap();
    assert_eq!(observed.action_id, lease.action_id);
    assert_eq!(observed.generation, 2);
    assert_eq!(observed.request["observation_only"], true);
    assert_ne!(observed.token, lease.token);
    assert!(store.renew(&lease).is_err());
    store
        .checkpoint(
            &observed,
            &json!({"status":"main_changed","summary":"compare confirmed no write","receipt":{}}),
        )
        .unwrap();
    let next = store.claim("third").unwrap().unwrap();
    assert_ne!(next.action_id, lease.action_id);
    assert_eq!(next.generation, 1);
}

#[test]
fn pending_main_denies_both_roots_and_failed_main_admits_only_its_recorded_repair() {
    let Some(f) = Fixture::start() else { return };
    f.seed(r#"INSERT INTO forge_agent.delivery_projects(owner_id,project_alias,repository)
        VALUES('fixture','homelab','fixture/homelab');
        INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,
        root_task_id,merge_commit,merge_tree,merge_receipt)
        SELECT owner_id,project_alias,'native',gen_random_uuid(),gen_random_uuid(),id,repeat('a',40),repeat('b',40),'{}'
        FROM forge_agent.coding_tasks WHERE title='first'"#);
    let mut store = f.store.create();
    assert!(store.claim("worker").unwrap().is_none());
    f.seed("UPDATE forge_agent.post_merge_verifications SET status='failed',receipt='{}' WHERE owner_id='fixture'");
    assert!(store.claim("worker").unwrap().is_none());
    f.seed("UPDATE forge_agent.delivery_operations SET status='admitted',task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='second') WHERE owner_id='fixture' AND kind='repair'");
    let repair = store.claim("worker").unwrap().unwrap();
    assert_eq!(repair.request["fixture"], "second");
    assert_eq!(repair.generation, 1);
    assert!(store.claim("another").unwrap().is_none());
}

#[test]
fn release_work_queue_does_not_unlock_main_until_the_observed_delta_is_persisted() {
    use forge_postgres::delivery_workers_adapter::PgDeliveryWorkers;
    use forge_work_publication::delivery_stores::{DeliveryStorePort, ObservedReleaseCandidate};
    let Some(f) = Fixture::start() else { return };
    f.seed(r#"INSERT INTO forge_agent.delivery_projects VALUES('fixture','homelab','fixture/homelab');
        INSERT INTO forge_agent.delivery_capability_grants VALUES('forge_coding_reconciler','fixture','homelab','observe',true);
        INSERT INTO forge_agent.post_merge_verification_grants VALUES('forge_coding_reconciler','fixture','homelab',true);"#);
    let db = PgDeliveryWorkers::new(PgConfig {
        host: f.cluster.root.display().to_string(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new("fixture")
    });
    let main = "c".repeat(40);
    let tree = "d".repeat(40);
    let base = "a".repeat(40);
    let observe = || {
        db.delivery_observe("homelab", "fixture/homelab", &main, &tree, None)
            .unwrap()
    };
    let initial = observe();
    assert_eq!(initial["candidate_due"], false);
    let id = uuid::Uuid::parse_str(initial["verification_id"].as_str().unwrap()).unwrap();
    // Model an already accepted main receipt as fixture input. This test
    // covers the candidate/claim transaction; protected CI verifies the receipt itself.
    f.seed(r#"UPDATE forge_agent.delivery_ledger SET verification_status='passed',
        verification_receipt=jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,'candidate_commit',commit_sha,'candidate_tree',tree_sha);
        INSERT INTO forge_agent.delivery_operations(verification_id,owner_id,project_alias,kind)
        SELECT verification_id,owner_id,project_alias,'release' FROM forge_agent.delivery_ledger;"#);
    let mut merges = f.store.create();
    assert!(
        merges.claim("worker").unwrap().is_none(),
        "queued release is not a verified candidate"
    );
    assert_eq!(observe()["candidate_due"], true);
    let record = |verification, baseline| {
        db.record_release_candidate(ObservedReleaseCandidate {
            verification,
            project: "homelab",
            repository: "fixture/homelab",
            commit: &main,
            tree: &tree,
            release_baseline: baseline,
        })
        .unwrap()
    };
    assert!(!record(uuid::Uuid::new_v4(), Some(&base)));
    assert!(merges.claim("worker").unwrap().is_none());
    assert!(record(id, Some(&base)));
    assert_eq!(observe()["candidate_due"], false);
    assert!(record(id, None));
    let client = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let row=f.rt.block_on(client.query_one("SELECT release_baseline,commit_sha,tree_sha,passing_receipt->>'result' FROM forge_agent.main_release_candidates WHERE verification_id=$1",&[&id])).unwrap();
    assert_eq!(row.get::<_, String>(0), base);
    assert_eq!(row.get::<_, String>(1), main);
    assert_eq!(row.get::<_, String>(2), tree);
    assert_eq!(row.get::<_, String>(3), "SUCCESS");
    assert_eq!(merges.claim("worker").unwrap().unwrap().generation, 1);
}

#[test]
fn mixed_workers_and_main_holds_fence_reobservation_before_the_same_action_can_write() {
    let Some(f) = Fixture::start() else { return };
    f.qualify_initial_head();
    f.seed(
        "UPDATE forge_external_workflow.workflows SET enabled=false
        WHERE root_task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='second')",
    );
    let mut current = f.store.create();
    let lease = current.claim("new-writer").unwrap().unwrap();
    let legacy =
        f.rt.block_on(f.cluster.connect("forge_coding_reconciler"))
            .unwrap();
    let old_claim = || {
        f.rt.block_on(legacy.query_one(
            "SELECT forge_external_workflow_delivery_api.claim('fixture','old-writer')",
            &[],
        ))
        .unwrap()
        .get::<_, Option<serde_json::Value>>(0)
    };
    current
        .checkpoint(
            &lease,
            &json!({"status":"pending","summary":"uncertain","receipt":{}}),
        )
        .unwrap();
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp();
        INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,
        root_task_id,merge_commit,merge_tree,merge_receipt)
        SELECT owner_id,project_alias,'native',gen_random_uuid(),gen_random_uuid(),id,repeat('a',40),repeat('b',40),'{}'
        FROM forge_agent.coding_tasks WHERE title='first'");
    assert!(old_claim().is_none());
    let observation = current.claim("observer").unwrap().unwrap();
    assert_eq!(observation.action_id, lease.action_id);
    assert_eq!(observation.request["observation_only"], true);
    assert!(current.renew(&lease).is_err());
    let response = json!({"status":"pending","summary":"unchanged","receipt":{
        "observation_generation":observation.generation, "observed_unchanged_main":"b".repeat(40),"expected_main":"b".repeat(40),
        "candidate_commit":"c".repeat(40),"candidate_tree":"d".repeat(40),"workflow_id":observation.workflow_id}});
    current.checkpoint(&observation, &response).unwrap();
    current.checkpoint(&observation, &response).unwrap();
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp()");
    assert!(old_claim().is_none());
    assert!(current.claim("premature-writer").unwrap().is_none());
    f.seed("UPDATE forge_agent.post_merge_verifications SET status='failed',receipt='{}' WHERE owner_id='fixture';
        UPDATE forge_agent.delivery_operations SET status='admitted',task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='first')
        WHERE owner_id='fixture' AND kind='repair'");
    assert!(
        old_claim().is_none(),
        "legacy claimant cannot take a recovery generation"
    );
    let resumed = current.claim("admitted-repair").unwrap().unwrap();
    assert_eq!(resumed.action_id, lease.action_id);
    assert_eq!(
        resumed.request["candidate_commit"],
        lease.request["candidate_commit"]
    );
    assert_eq!(resumed.request["observation_only"], false);
    assert_eq!(resumed.request["previous_receipt"], response["receipt"]);
    assert_eq!(resumed.generation, observation.generation + 1);
    assert_ne!(resumed.token, observation.token);
    assert!(current.renew(&observation).is_err());
    // Simulate an unavailable upstream which returns its *previous* receipt.
    // Even a worker that retains the marker cannot promote it to this generation.
    current.checkpoint(&resumed, &response).unwrap();
    f.seed("UPDATE forge_external_workflow.actions SET poll_after=clock_timestamp()");
    let reobserve = current.claim("restart").unwrap().unwrap();
    assert_eq!(reobserve.action_id, resumed.action_id);
    assert_eq!(reobserve.request["observation_only"], true);
}
