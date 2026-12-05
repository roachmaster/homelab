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
 'candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),'integration_base',repeat('b',40),
 'gate_manifest_sha256',repeat('e',64),'verification',jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,
    'candidate_commit',repeat('c',40),'candidate_tree',repeat('d',40),'gate_manifest_sha256',repeat('e',64)))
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
        verification_receipt=jsonb_build_object('result','SUCCESS','cleanup_confirmed',true,'candidate_commit',commit_sha,'candidate_tree',tree_sha,
            'action_id','a93df79a-bbc1-4d5d-ae61-f526039c8763','check_receipt_sha256',repeat('e',64),
            'expected_main',commit_sha,'branch_scope','main','verification_profile','forge-sdlc-jenkins-v4',
            'gate_manifest_sha256','forge-sdlc-jenkins-v4:main');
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
    // A promoted ref may still be on the preceding release. Only an admitted
    // candidate for the same project and repository queues an immutable build.
    assert_eq!(observe()["release_build_due"], true);
    assert!(!db
        .observe_promoted_build("homelab", "fixture/homelab", &base)
        .unwrap());
    assert!(!db
        .observe_promoted_build("homelab", "different/repo", &main)
        .unwrap());
    assert!(db
        .observe_promoted_build("ungranted", "fixture/homelab", &main)
        .is_err());
    // Simulate a stored historical receipt for a different gate. Re-observing
    // the release must not create a build from this unsupported evidence.
    f.seed(
        "UPDATE forge_agent.main_release_candidates SET passing_receipt=jsonb_set(passing_receipt,
        '{gate_manifest_sha256}', to_jsonb('forge-sdlc-jenkins-v4:branch/test'::text))",
    );
    assert!(!db
        .observe_promoted_build("homelab", "fixture/homelab", &main)
        .unwrap());
    assert_eq!(observe()["release_build_due"], false);
    let direct =
        f.rt.block_on(f.cluster.connect("forge_coding_reconciler"))
            .unwrap();
    f.rt.block_on(direct.batch_execute("SET forge.coding_owner='fixture'"))
        .unwrap();
    let unsupported=f.rt.block_on(direct.query_one("SELECT forge_coding_reconciler_api.observe_promoted_build('homelab','fixture/homelab',$1)",&[&main])).unwrap_err();
    assert_eq!(
        unsupported.code().unwrap().code(),
        "22023",
        "direct build admission remains strict"
    );
    assert!(f
        .rt
        .block_on(client.query("SELECT FROM forge_agent.release_build_orders", &[]))
        .unwrap()
        .is_empty());
    f.seed(
        "UPDATE forge_agent.main_release_candidates SET passing_receipt=jsonb_set(passing_receipt,
        '{gate_manifest_sha256}', to_jsonb('forge-sdlc-jenkins-v4:main'::text))",
    );
    release_source_attempts(&f, &db, &main, &tree, &base);
    for _ in 0..2 {
        assert!(db
            .observe_promoted_build("homelab", "fixture/homelab", &main)
            .unwrap());
    }
    let rows =
        f.rt.block_on(client.query(
            "SELECT verification_id, promoted_commit, promoted_tree,
        main_action::text,receipt_sha256,gate_contract FROM forge_agent.release_build_orders",
            &[],
        ))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, uuid::Uuid>(0), id);
    assert_eq!(rows[0].get::<_, String>(1), main);
    assert_eq!(rows[0].get::<_, String>(2), tree);
    assert_eq!(
        rows[0].get::<_, String>(3),
        "a93df79a-bbc1-4d5d-ae61-f526039c8763"
    );
    assert_eq!(rows[0].get::<_, String>(4), "e".repeat(64));
    assert_eq!(
        rows[0].get::<_, String>(5),
        forge_jenkins::native_policy::native_gate_contract("main").unwrap()
    );
    assert_eq!(observe()["release_build_due"], false);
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

#[test]
fn expired_write_is_observed_without_reopening_execution_and_settles_once_under_the_root() {
    let Some(f) = Fixture::start() else { return };
    f.qualify_initial_head();
    f.seed(
        "UPDATE forge_external_workflow.actions SET generation=9998 WHERE source_key='first';
        UPDATE forge_external_workflow.workflows SET enabled=false
        WHERE root_task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='second')",
    );
    // A claimed generation this high normally observes before attempting another write.
    let mut worker = f.store.create();
    let previous = worker.claim("original").unwrap().unwrap();
    let ambiguous = json!({"status":"pending","receipt":{},"summary":"transport lost"});
    worker.checkpoint(&previous, &ambiguous).unwrap();
    f.seed("UPDATE forge_external_workflow.actions SET generation=10000 WHERE source_key='first';
        UPDATE forge_external_workflow.workflows SET phase='escalated'
            WHERE root_task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='first');
        SET forge.coding_owner='fixture';
        SELECT forge_coding_reconciler_api.agent_branch_acquire('homelab','muse-db-primary','feature/muse','branch/muse',
            'external_workflow',workflow_id,root_task_id,active_task_id)
        FROM forge_external_workflow.workflows WHERE phase='escalated'");
    let reservations = || {
        let client =
            f.rt.block_on(f.cluster.connect("forge_coding_reconciler"))
                .unwrap();
        f.rt.block_on(client.batch_execute("SET forge.coding_owner='fixture'"))
            .unwrap();
        f.rt.block_on(client.query_one(
            "SELECT forge_coding_reconciler_api.agent_branch_reconcilable_reservations(10)",
            &[],
        ))
        .unwrap()
        .get::<_, serde_json::Value>(0)
    };
    assert_eq!(reservations(), json!([]));
    let ticket = worker.claim("observer").unwrap().unwrap();
    assert_eq!(ticket.kind, "expired_merge_observation");
    assert_eq!(ticket.request["observation_only"], true);
    assert!(worker.claim("competitor").unwrap().is_none());
    let pending = json!({"status":"pending","receipt":{},"summary":"upstream unavailable"});
    worker.checkpoint(&ticket, &pending).unwrap();
    assert!(worker.claim("other-writer").unwrap().is_none());
    f.seed("UPDATE forge_agent.expired_merge_observations SET next_poll=clock_timestamp()");
    let next = worker.claim("replacement").unwrap().unwrap();
    assert_eq!(next.action_id, ticket.action_id);
    assert_ne!(next.token, ticket.token);
    assert!(worker.renew(&ticket).is_err());
    let pass = json!({"status":"merged","summary":"verified in upstream history","receipt":{
        "workflow_id":next.workflow_id,"candidate_commit":"c".repeat(40),"merge_commit":"c".repeat(40),
        "candidate_tree":"d".repeat(40),"expected_main":"b".repeat(40)
    }});
    let mut wrong = pass.clone();
    wrong["receipt"]["candidate_tree"] = json!("1".repeat(40));
    assert!(worker.checkpoint(&next, &wrong).is_err());
    assert_eq!(worker.checkpoint(&next, &pass).unwrap(), pass);
    assert_eq!(worker.checkpoint(&next, &pass).unwrap(), pass);
    assert!(worker.checkpoint(&next, &wrong).is_err());
    assert!(worker.checkpoint(&previous, &ambiguous).is_err());
    let terminal = reservations();
    assert_eq!(terminal.as_array().unwrap().len(), 1);
    assert_eq!(terminal[0]["active_scope_id"], next.workflow_id);
    assert_eq!(terminal[0]["terminal_reason"], "failed_terminal");
    assert_eq!(terminal[0]["reservation_epoch"], 1);
    f.seed("UPDATE forge_external_workflow.delivery_grants SET enabled=false");
    assert!(
        worker.checkpoint(&next, &pass).is_err(),
        "replay after grant revocation"
    );
    f.seed("UPDATE forge_external_workflow.delivery_grants SET enabled=true");
    let client = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let id = uuid::Uuid::parse_str(&next.action_id).unwrap();
    let rows=f.rt.block_on(client.query(
        "SELECT a.status,a.generation,o.settled,v.correlation_id=t.correlation_id
           FROM forge_external_workflow.actions a JOIN forge_agent.expired_merge_observations o USING(action_id)
           JOIN forge_agent.post_merge_verifications v ON v.source_action_id=a.action_id
           JOIN forge_agent.coding_tasks t ON t.id=v.root_task_id WHERE a.action_id=$1", &[&id])).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, String>(0), "completed");
    assert_eq!(rows[0].get::<_, i32>(1), 10000);
    assert!(rows[0].get::<_, bool>(2) && rows[0].get::<_, bool>(3));
    assert!(worker
        .claim("still-waiting-for-new-main")
        .unwrap()
        .is_none());
}

#[test]
fn deadline_observer_keeps_the_project_until_a_changed_main_is_independently_registered() {
    let Some(f) = Fixture::start() else { return };
    f.qualify_initial_head();
    f.seed("UPDATE forge_external_workflow.actions SET generation=10000 WHERE source_key='first'");
    let mut worker = f.store.create();
    let observer = worker.claim("observer").unwrap().unwrap();
    let mut proof = json!({"status":"pending","summary":"observed base","receipt":{
        "workflow_id":observer.workflow_id,"candidate_commit":"c".repeat(40),"merge_commit":"c".repeat(40),
        "candidate_tree":"d".repeat(40),"expected_main":"b".repeat(40),"observed_unchanged_main":"b".repeat(40),
        "observation_generation":observer.generation+1}});
    assert!(worker.checkpoint(&observer, &proof).is_err());
    assert!(worker.claim("competitor").unwrap().is_none());
    proof["receipt"]["observation_generation"] = json!(observer.generation);
    assert_eq!(
        worker.checkpoint(&observer, &proof).unwrap()["status"],
        "pending"
    );
    assert!(worker.claim("competitor").unwrap().is_none());
    f.seed("UPDATE forge_agent.expired_merge_observations SET next_poll=clock_timestamp()");
    let second = worker.claim("recheck").unwrap().unwrap();
    let mut changed = proof.clone();
    changed["status"] = json!("main_changed");
    changed["receipt"]
        .as_object_mut()
        .unwrap()
        .remove("observed_unchanged_main");
    changed["receipt"]["observed_main"] = json!("a".repeat(40));
    assert_eq!(
        worker.checkpoint(&second, &changed).unwrap()["status"],
        "pending"
    );
    // The real protected source observer registers the current Git OID. Its
    // verification still controls all later Main admission.
    use forge_work_publication::delivery_stores::DeliveryStorePort;
    let db = forge_postgres::delivery_workers_adapter::PgDeliveryWorkers::new(PgConfig {
        host: f.cluster.root.display().to_string(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new("fixture")
    });
    db.delivery_observe(
        "homelab",
        "fixture/homelab",
        &"a".repeat(40),
        &"e".repeat(40),
        Some(&"b".repeat(40)),
    )
    .unwrap();
    f.seed("UPDATE forge_agent.expired_merge_observations SET next_poll=clock_timestamp()");
    let third = worker.claim("recheck").unwrap().unwrap();
    assert_eq!(
        worker.checkpoint(&third, &changed).unwrap()["status"],
        "main_changed"
    );
    assert!(worker
        .claim("new-head-still-needs-verification")
        .unwrap()
        .is_none());
}

/// Legacy workers can settle a merge before its parent records the post-merge verification.
/// An observer reconstructs only the missing link, preserving the accepted checkpoint.
#[test]
fn completed_orphan_retains_the_original_receipt_when_main_verification_is_recovered() {
    let Some(f) = Fixture::start() else { return };
    f.qualify_initial_head();
    f.seed(
        "UPDATE forge_external_workflow.workflows SET enabled=false
        WHERE root_task_id=(SELECT id FROM forge_agent.coding_tasks WHERE title='second')",
    );
    let mut worker = f.store.create();
    let write = worker.claim("writer").unwrap().unwrap();
    let original = json!({"status":"merged","summary":"original","receipt":{"workflow_id":write.workflow_id,
        "candidate_commit":"c".repeat(40),"merge_commit":"c".repeat(40),"expected_main":"b".repeat(40),
        "candidate_tree":"d".repeat(40)}});
    worker.checkpoint(&write, &original).unwrap();
    f.seed("UPDATE forge_external_workflow.workflows SET phase='cancelled' WHERE enabled");
    let observer = worker.claim("observer").unwrap().unwrap();
    assert_eq!(observer.kind, "expired_merge_observation");
    let mut observed = original.clone();
    observed["summary"] = json!("rediscovered in protected upstream");
    assert_eq!(worker.checkpoint(&observer, &observed).unwrap(), original);
    assert_eq!(worker.checkpoint(&write, &original).unwrap(), original);
    assert!(worker.claim("again").unwrap().is_none());
    let client = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let row =
        f.rt.block_on(client.query_one(
            "SELECT v.merge_receipt, v.correlation_id=t.correlation_id,
        o.predecessor_result, a.result FROM forge_agent.post_merge_verifications v
        JOIN forge_external_workflow.actions a ON a.action_id=v.source_action_id
        JOIN forge_agent.expired_merge_observations o USING(action_id)
        JOIN forge_agent.coding_tasks t ON t.id=v.root_task_id WHERE a.source_key='first'",
            &[],
        ))
        .unwrap();
    assert_eq!(row.get::<_, serde_json::Value>(0), original);
    assert!(row.get::<_, bool>(1));
    assert_eq!(row.get::<_, serde_json::Value>(2), original);
    assert_eq!(row.get::<_, serde_json::Value>(3), original);
}

/// Executed by the protected PG16 target. The owner fixture advances only database
/// deadlines, while both competing claimants use the normal scoped adapter.
fn release_source_attempts(
    f: &Fixture,
    db: &forge_postgres::delivery_workers_adapter::PgDeliveryWorkers,
    main: &str,
    tree: &str,
    base: &str,
) {
    use forge_work_publication::delivery_stores::{
        DeliveryStorePort, ReleaseRefAttempt, ReleaseRefOutcome,
    };
    let new = || ReleaseRefAttempt {
        project: "homelab",
        repository: "fixture/homelab",
        commit: main,
        tree,
        previous: Some(base),
        token: uuid::Uuid::new_v4(),
    };
    let first = new();
    let replacement = new();
    assert!(db
        .next_release_ref(first.project, first.repository)
        .unwrap()
        .is_none());
    assert!(!db.claim_release_ref(&first).unwrap());
    f.seed("INSERT INTO forge_agent.release_ref_grants VALUES('forge_coding_reconciler','fixture','homelab','fixture/homelab',true)");
    let target = db
        .next_release_ref(first.project, first.repository)
        .unwrap()
        .unwrap();
    assert_eq!((target.commit.as_str(), target.tree.as_str()), (main, tree));
    assert!(
        !db.claim_release_ref(&ReleaseRefAttempt {
            previous: None,
            ..new()
        })
        .unwrap(),
        "cannot recreate a previously observed release"
    );
    let fence = std::sync::Barrier::new(2);
    let won = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            fence.wait();
            db.claim_release_ref(&replacement).unwrap()
        });
        fence.wait();
        let one = db.claim_release_ref(&first).unwrap();
        assert_ne!(
            one,
            other.join().unwrap(),
            "exactly one concurrent session acquires the repository"
        );
        one
    });
    let (first, replacement) = if won {
        (first, replacement)
    } else {
        (replacement, first)
    };
    assert!(!db.claim_release_ref(&replacement).unwrap());
    assert!(!db
        .finish_release_ref(&replacement, Some(main), ReleaseRefOutcome::Accepted)
        .unwrap());
    assert!(db
        .finish_release_ref(&first, None, ReleaseRefOutcome::RemoteUnavailable)
        .unwrap());
    assert!(
        db.finish_release_ref(&first, None, ReleaseRefOutcome::RemoteUnavailable)
            .unwrap(),
        "identical lost response"
    );
    assert!(
        !db.finish_release_ref(&first, Some(main), ReleaseRefOutcome::Accepted)
            .unwrap(),
        "conflicting replay"
    );
    assert!(db.claim_release_ref(&replacement).unwrap());
    assert!(db
        .finish_release_ref(&replacement, Some(base), ReleaseRefOutcome::DifferentRef)
        .unwrap());
    let last = new();
    assert!(db.claim_release_ref(&last).unwrap());
    assert!(db
        .finish_release_ref(&last, None, ReleaseRefOutcome::RemoteUnavailable)
        .unwrap());
    assert!(db
        .next_release_ref(first.project, first.repository)
        .unwrap()
        .is_none());
    f.seed("UPDATE forge_agent.release_ref_attempts SET retry_after=clock_timestamp()-interval '1 minute' WHERE status='exhausted'");
    let retry = new();
    assert!(db.claim_release_ref(&retry).unwrap());
    f.seed("UPDATE forge_agent.release_ref_attempts SET lease_until=clock_timestamp()-interval '1 second' WHERE status='running'");
    let live = new();
    assert!(db.claim_release_ref(&live).unwrap());
    assert!(!db
        .finish_release_ref(&retry, Some(main), ReleaseRefOutcome::Accepted)
        .unwrap());
    assert!(db
        .finish_release_ref(&live, None, ReleaseRefOutcome::RemoteUnavailable)
        .unwrap());
    assert!(db
        .observe_promoted_build(first.project, first.repository, main)
        .unwrap());
    assert!(
        db.finish_release_ref(&live, None, ReleaseRefOutcome::RemoteUnavailable)
            .unwrap(),
        "the original lost settlement response still replays after confirmation"
    );
    assert!(!db
        .finish_release_ref(&live, Some(main), ReleaseRefOutcome::Accepted)
        .unwrap());
    assert!(!db.claim_release_ref(&new()).unwrap());
    let connection = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let rows =
        f.rt.block_on(connection.query(
            "SELECT attempt,status FROM forge_agent.release_ref_attempts ORDER BY started_at,token",
            &[],
        ))
        .unwrap();
    let history: Vec<(i32, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(
        history,
        vec![
            (1, "uncertain".into()),
            (2, "retry".into()),
            (3, "exhausted".into()),
            (1, "uncertain".into()),
            (2, "confirmed".into())
        ]
    );
}
