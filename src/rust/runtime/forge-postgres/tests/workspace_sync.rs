//! Protected-main validation of the owner-scoped workspace ledger on PostgreSQL 16.

#![cfg(feature = "test-support")]

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::{
    boot::register_workspace_store,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_work::worker::workspace_sync::{
    Acquire, Assignment, RepairStore, SyncScope, SyncStoreRequest, SyncStoreResponse,
};
use std::sync::Barrier;
use uuid::Uuid;

#[test]
fn database_serializes_writers_on_an_assigned_claim() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let config = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-codex-workspace".into(),
        branch: "feature/codex".into(),
    };
    let store = |assignment: Assignment| {
        let frozen = Registry::new()
            .register(register_workspace_store(config.clone(), assignment, Uuid::new_v4()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        frozen.into_factories().1.create().unwrap()
    };
    let first = store(assignment.clone());
    let second = store(assignment.clone());
    let lease_a = Uuid::new_v4();
    let lease_b = Uuid::new_v4();
    let barrier = Barrier::new(2);
    let (won_a, won_b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            first.acquire_feature(lease_a).unwrap()
        });
        let b = scope.spawn(|| {
            barrier.wait();
            second.acquire_feature(lease_b).unwrap()
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(won_a, won_b);

    let foreign_scope = store(Assignment {
        scope: SyncScope {
            project: "other-project".into(),
            ..assignment.scope.clone()
        },
        ..assignment.clone()
    });
    assert_eq!(
        foreign_scope.acquire_feature(Uuid::new_v4()).unwrap_err(),
        "adapter protocol error: workspace assignment is not enrolled"
    );
    let (winner, loser) = if won_a {
        (lease_a, lease_b)
    } else {
        (lease_b, lease_a)
    };
    let revision = "a".repeat(40);
    // The production M28 insertion drives M63 in the same transaction.
    // No caller directly assigns a desired revision to the proxy.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(cluster.admin_exec(&[
        r#"INSERT INTO forge_agent.coding_tasks(owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
          VALUES ('mission-control','homelab','ef9990ba-a143-4807-9fa3-c8c0302bc601','workspace-projection-test',repeat('a',64),repeat('b',40),'plan','muse-db-primary','Fixture','Fixture prompt','Fixture acceptance',
          jsonb_build_object('version',2,'backend','muse','model','external-runner','resource_profile','forge-external-db-v1','mode','plan','generation_token_limit',NULL,'policy_digest',repeat('a',64)),repeat('a',64),'queued',1,false)"#,
        "INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,root_task_id,merge_commit,merge_tree,merge_receipt) SELECT owner_id,project_alias,'native',gen_random_uuid(),gen_random_uuid(),id,repeat('a',40),repeat('b',40),'{}'::jsonb FROM forge_agent.coding_tasks WHERE idempotency_key='workspace-projection-test'",
    ], false)).unwrap();
    let acquire = || SyncStoreRequest::Acquire(assignment.scope.clone());
    assert!(matches!(
        second.execute(acquire()).unwrap(),
        SyncStoreResponse::Acquired(Acquire::Busy)
    ));
    assert!(!second.release_feature(loser).unwrap());
    assert!(first.release_feature(winner).unwrap());
    let acquired = second.execute(acquire()).unwrap();
    assert!(
        matches!(&acquired, SyncStoreResponse::Acquired(Acquire::Granted(attempt)) if attempt.main_revision == revision)
    );
    assert_eq!(second.execute(acquire()).unwrap(), acquired);
    assert!(matches!(
        first.execute(acquire()).unwrap(),
        SyncStoreResponse::Acquired(Acquire::Busy)
    ));
    assert!(first.acquire_repair().unwrap().is_none());
    // A disconnected successor does not replace the target while the old
    // writer is live. The missing link makes both later receipts reachable.
    runtime.block_on(async {
        let client = cluster.connect("postgres").await.unwrap();
        let insertion = "INSERT INTO forge_agent.post_merge_verifications(owner_id,project_alias,source_kind,workflow_id,source_action_id,root_task_id,merge_commit,merge_tree,merge_receipt)
            SELECT owner_id,project_alias,'external',$1,gen_random_uuid(),id,$2,repeat('f',40),jsonb_build_object('receipt',jsonb_build_object('expected_main',$3::text))
            FROM forge_agent.coding_tasks WHERE idempotency_key='workspace-projection-test'
            ON CONFLICT (owner_id,project_alias,source_kind,workflow_id,merge_commit) DO NOTHING";
        for (revision, parent, expected, sequence) in [
            ("d", "c", "a", 1_i64), ("c", "b", "a", 1), ("b", "a", "d", 2)
        ] {
            let id = Uuid::new_v4();
            let target = revision.repeat(40);
            let previous = parent.repeat(40);
            assert_eq!(client.execute(insertion, &[&id,&target,&previous]).await.unwrap(),1);
            assert_eq!(client.execute(insertion, &[&id,&target,&previous]).await.unwrap(),0);
            let observed = client.query_one("SELECT revision,sequence FROM forge_agent.workspace_main_target WHERE owner_id='mission-control' AND project_alias='homelab'",&[]).await.unwrap();
            assert_eq!(observed.get::<_,String>(0),expected.repeat(40));
            assert_eq!(observed.get::<_,i64>(1),sequence);
        }
        let count: i64 = client.query_one("SELECT count(*) FROM forge_agent.workspace_merge_wakeups WHERE owner_id='mission-control' AND project_alias='homelab' AND published_at IS NULL",&[]).await.unwrap().get(0);
        assert_eq!(count,4);
    });

    exercise_workspace_relay(&cluster, &runtime, &config);
    assert_eq!(second.execute(acquire()).unwrap(), acquired);
    assert!(matches!(
        first.execute(acquire()).unwrap(),
        SyncStoreResponse::Acquired(Acquire::Busy)
    ));

    let agy = Assignment {
        scope: SyncScope {
            agent: "agy".into(),
            ..assignment.scope.clone()
        },
        namespace: "cicd".into(),
        claim: "forge-agy-proxy-smoke-workspace".into(),
        branch: "feature/agy".into(),
    };
    let holder = Uuid::new_v4();
    let proxy =
        forge_postgres::boot::installed_workspace_proxy(config.clone(), agy.clone(), holder)
            .unwrap();
    for _ in 0..2 {
        assert_eq!(
            proxy.run(()).unwrap(),
            forge_work::worker::workspace_sync::Turn::Sync(
                forge_work::worker::workspace_sync::SyncOutcome::Pending
            )
        );
    }
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let jobs = admin
            .query(
                "SELECT lease,intent FROM forge_agent.workspace_job_orders WHERE agent='agy'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(jobs.len(), 1);
        let lease: Uuid = jobs[0].get(0);
        let intent: serde_json::Value = jobs[0].get(1);
        assert_eq!(intent["lease"], lease.to_string());
        assert_eq!(intent["assignment"], serde_json::json!(agy));
        assert_eq!(intent["main"], "d".repeat(40));
        let supervisor=cluster.connect("forge_workspace_supervisor").await.unwrap();
        let query="SELECT forge_workspace_supervisor_api.writer_grant($1,$2,$3)";
        let job=Uuid::new_v4();
        let pod=Uuid::new_v4();
        let pending=supervisor.query_one("SELECT intent FROM forge_workspace_supervisor_api.pending() WHERE lease=$1",&[&lease]).await.unwrap();
        assert_eq!(pending.get::<_,serde_json::Value>(0),intent);
        let first:serde_json::Value=supervisor.query_one(query,&[&lease,&job,&pod]).await.unwrap().get(0);
        let again:serde_json::Value=supervisor.query_one(query,&[&lease,&job,&pod]).await.unwrap().get(0);
        assert_eq!(first,again);assert_eq!(first["pod_uid"],pod.to_string());assert_eq!(first["job_uid"],job.to_string());
        assert!(first["generation"].as_i64().unwrap()>0);
        for (l,j,p) in [(lease,Uuid::new_v4(),pod),(lease,job,Uuid::new_v4()),(Uuid::new_v4(),job,pod)]{
            assert!(supervisor.query_one(query,&[&l,&j,&p]).await.unwrap().get::<_,Option<serde_json::Value>>(0).is_none());
        }
        for principal in ["forge_agent","forge_coding_worker"]{
            assert!(cluster.connect(principal).await.unwrap().query_one(query,&[&lease,&job,&pod]).await.is_err());
        }
        observe_stall(&cluster,lease,job,pod).await;
        let record="SELECT forge_workspace_supervisor_api.record_stop($1,$2,$3,$4)";
        let mut evidence=serde_json::json!({"pod":{"metadata":{"uid":pod,"namespace":"cicd","ownerReferences":[{"apiVersion":"batch/v1","kind":"Job","uid":job,"controller":true}]},"status":{"phase":"Succeeded"}},"outcome":{"status":"published"}});
        assert!(!supervisor.query_one(record,&[&lease,&job,&pod,&evidence]).await.unwrap().get::<_,bool>(0));
        evidence["outcome"]=serde_json::json!({"status":"retry","reason":"fetch unavailable"});
        assert!(!supervisor.query_one(record,&[&lease,&job,&pod,&evidence]).await.unwrap().get::<_,bool>(0));
        evidence["pod"]["kind"]=serde_json::json!("Pod");
        evidence["pod"]["apiVersion"]=serde_json::json!("v1");
        evidence["pod"]["spec"]=serde_json::json!({"containers":[{"name":"writer"}]});
        evidence["pod"]["status"]["containerStatuses"]=serde_json::json!([{"name":"writer","state":{"terminated":{
            "exitCode":0,"finishedAt":"2026-12-05T07:00:00Z","message":evidence["outcome"].to_string()}}}]);
        exercise_oom_stop(&cluster, lease, job, pod, &evidence).await;
        exercise_prepared_input(&cluster, &first, &evidence).await;
        for _ in 0..2{assert!(supervisor.query_one(record,&[&lease,&job,&pod,&evidence]).await.unwrap().get::<_,bool>(0));}
        assert!(supervisor.query("SELECT * FROM forge_workspace_supervisor_api.pending() WHERE lease=$1",&[&lease]).await.unwrap().is_empty());
        assert!(admin.query_one("SELECT recovered_at IS NOT NULL FROM forge_workspace_supervisor_api.workspace_stall_dead_letters WHERE lease=$1",&[&lease]).await.unwrap().get::<_,bool>(0));
        let recorded=admin.query_one("SELECT result FROM forge_agent.workspace_job_orders WHERE lease=$1",&[&lease]).await.unwrap();
        assert_eq!(recorded.get::<_,serde_json::Value>(0),evidence);
    });
    let recovery = Assignment {
        scope: SyncScope {
            agent: "grok".into(),
            ..assignment.scope.clone()
        },
        namespace: "cicd".into(),
        claim: "forge-grok-proxy-smoke-workspace".into(),
        branch: "feature/grok".into(),
    };
    let recovery_proxy = forge_postgres::boot::installed_workspace_proxy(
        config.clone(),
        recovery.clone(),
        Uuid::new_v4(),
    )
    .unwrap();
    use forge_work::worker::workspace_sync::{Settlement, SyncOutcome, Turn};
    assert_eq!(
        recovery_proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Pending)
    );
    let open_grant = async || {
        let admin = cluster.connect("postgres").await.unwrap();
        let controller = cluster.connect("forge_workspace_supervisor").await.unwrap();
        let lease:Uuid=admin.query_one("SELECT lease FROM forge_workspace_supervisor_api.pending() WHERE intent#>>'{assignment,scope,agent}'='grok'", &[]).await.unwrap().get(0);
        let job = Uuid::new_v4();
        let pod = Uuid::new_v4();
        let grant: serde_json::Value = controller
            .query_one(
                "SELECT forge_workspace_supervisor_api.writer_grant($1,$2,$3)",
                &[&lease, &job, &pod],
            )
            .await
            .unwrap()
            .get(0);
        (lease, job, pod, grant)
    };
    let record_oom = async |lease: Uuid, job: Uuid, pod: Uuid| {
        use serde_json::json;
        let controller = cluster.connect("forge_workspace_supervisor").await.unwrap();
        let evidence = json!({"pod":{"apiVersion":"v1","kind":"Pod","metadata":{"namespace":"cicd","uid":pod,
          "ownerReferences":[{"apiVersion":"batch/v1","kind":"Job","uid":job,"controller":true}]},
          "spec":{"containers":[{"name":"writer"}]},"status":{"phase":"Failed","containerStatuses":[{"name":"writer","state":{"terminated":{
          "reason":"OOMKilled","exitCode":137,"finishedAt":"2026-12-05T07:02:00Z"}}}]}}, "outcome":{"status":"oom_killed"}});
        assert!(controller
            .query_one(
                "SELECT forge_workspace_supervisor_api.record_oom($1,$2,$3,$4)",
                &[&lease, &job, &pod, &evidence]
            )
            .await
            .unwrap()
            .get::<_, bool>(0));
    };
    let (lease, job, pod, original) = runtime.block_on(open_grant());
    assert!(original.get("stopped_predecessor").is_none());
    runtime.block_on(record_oom(lease, job, pod));
    assert_eq!(
        recovery_proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Settled(Settlement::RetryScheduled))
    );
    assert_eq!(
        recovery_proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Pending)
    );
    let (next, other_job, other_pod, successor) = runtime.block_on(open_grant());
    assert_ne!(next, lease);
    assert_eq!(
        successor["stopped_predecessor"],
        serde_json::json!({"lease":lease,"job_uid":job,"pod_uid":pod,"generation":original["generation"]})
    );
    assert_eq!(successor["assignment"], serde_json::json!(recovery));
    runtime.block_on(record_oom(next, other_job, other_pod));
    assert_eq!(
        recovery_proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Settled(Settlement::RetryScheduled))
    );
    let feature = store(recovery.clone());
    assert!(
        !feature.acquire_feature(Uuid::new_v4()).unwrap(),
        "ordinary writers wait for successful sync"
    );
    assert_eq!(
        recovery_proxy.run(()).unwrap(),
        Turn::Sync(SyncOutcome::Pending)
    );
    let third = runtime.block_on(open_grant()).3;
    assert_eq!(
        third["stopped_predecessor"],
        serde_json::json!({"lease":next,"job_uid":other_job,"pod_uid":other_pod,"generation":successor["generation"]})
    );
    let wrong = store(Assignment {
        claim: "different-workspace".into(),
        ..assignment.clone()
    });
    assert!(wrong.execute(acquire()).unwrap_err().contains("stored PVC"));
}

/// A stopped writer can queue its exact bundle once. Use a transaction so
/// the ordinary recovery test can exercise the same original lease afterward.
async fn exercise_prepared_input(
    cluster: &DisposablePostgresCluster,
    grant: &serde_json::Value,
    evidence: &serde_json::Value,
) {
    use serde_json::{json, Value};
    let uid = |k: &str| grant[k].as_str().unwrap().parse::<Uuid>().unwrap();
    let (lease, job, pod) = (uid("lease"), uid("job_uid"), uid("pod_uid"));
    let mut connection = cluster.connect("postgres").await.unwrap();
    let tx = connection.transaction().await.unwrap();
    tx.batch_execute("SET LOCAL ROLE forge_workspace_supervisor")
        .await
        .unwrap();
    let record = "SELECT forge_workspace_supervisor_api.record_prepared($1,$2,$3,$4)";
    let checkout = json!({
        "attempt":{"scope":grant["assignment"]["scope"],"lease":lease,"main_revision":grant["main"]},
        "assigned_branch":grant["assignment"]["branch"],"fetched_feature":"1".repeat(40),
        "checkpoint":"2".repeat(40),"candidate":"3".repeat(40),"candidate_tree":"4".repeat(40),
        "bundle":{"bytes":8192,"sha256":"a".repeat(64)}
    });
    let record_input = async |statement: &str, job: Uuid, input: &Value| -> bool {
        let mut observed = evidence.clone();
        observed["outcome"] = json!({"status":"prepared","checkout":input});
        observed["pod"]["status"]["containerStatuses"][0]["state"]["terminated"]["message"] =
            json!(observed["outcome"].to_string());
        tx.query_one(statement, &[&lease, &job, &pod, &observed])
            .await
            .unwrap()
            .get(0)
    };
    for (field, value) in [
        ("/attempt/scope/agent", json!("grok")),
        ("/attempt/lease", json!(Uuid::new_v4())),
        ("/attempt/main_revision", json!("5".repeat(40))),
        ("/assigned_branch", json!("main")),
        ("/bundle/sha256", json!("invalid")),
        ("/bundle/bytes", json!(134217729)),
        ("/candidate_tree", json!("unusable")),
    ] {
        let mut wrong = checkout.clone();
        *wrong.pointer_mut(field).unwrap() = value;
        assert!(!record_input(record, job, &wrong).await, "{field}");
    }
    assert!(!record_input(record, Uuid::new_v4(), &checkout).await);
    assert_eq!(
        tx.query(
            "SELECT lease FROM forge_workspace_supervisor_api.pending() WHERE lease=$1",
            &[&lease]
        )
        .await
        .unwrap()
        .len(),
        1
    );
    let previous = "SELECT forge_workspace_supervisor_api.record_stop($1,$2,$3,$4)";
    let mut legacy = checkout.clone();
    legacy.as_object_mut().unwrap().remove("bundle");
    for (input, expected) in [(&legacy, "capture_required"), (&checkout, "bundle_ready")] {
        tx.batch_execute("SAVEPOINT previous_client").await.unwrap();
        assert!(record_input(previous, job, input).await);
        assert!(record_input(previous, job, input).await);
        tx.batch_execute("RESET ROLE").await.unwrap();
        let row=tx.query_one("SELECT input_state,checkout FROM forge_agent.workspace_verification_inputs WHERE lease=$1",&[&lease]).await.unwrap();
        assert_eq!(row.get::<_, String>(0), expected);
        assert_eq!(&row.get::<_, Value>(1), input);
        tx.batch_execute(
            "ROLLBACK TO SAVEPOINT previous_client; RELEASE SAVEPOINT previous_client",
        )
        .await
        .unwrap();
    }
    let mut extra = checkout.clone();
    extra["bundle"]["unrecognized"] = json!(true);
    assert!(!record_input(record, job, &extra).await);
    assert!(record_input(record, job, &checkout).await);
    assert!(record_input(record, job, &checkout).await);
    let mut replacement = checkout.clone();
    replacement["bundle"]["bytes"] = json!(8193);
    assert!(!record_input(record, job, &replacement).await);
    tx.batch_execute("RESET ROLE").await.unwrap();
    let row=tx.query_one("SELECT i.verification_id,i.generation,i.job_uid,i.pod_uid,i.checkout,o.result IS NULL,
        NOT has_table_privilege('forge_workspace_supervisor',i.tableoid,'SELECT')
        FROM forge_agent.workspace_verification_inputs i JOIN forge_agent.workspace_job_orders o USING(lease)
        WHERE i.lease=$1",&[&lease]).await.unwrap();
    // PostgreSQL preserves numbers wider than Rust's ordinary JSON number.
    // An all-digit number can match a hex regex while failing the Rust DTO.
    for (path, digits) in [("candidate", 40), ("bundle,sha256", 64)] {
        let invalid = tx
            .query_one(
                "SELECT forge_agent.workspace_input_state($1,$2,
            jsonb_set($3,string_to_array($4,','),repeat('1',$5)::jsonb)) IS NULL",
                &[grant, &lease, &checkout, &path, &digits],
            )
            .await
            .unwrap();
        assert!(invalid.get::<_, bool>(0));
    }
    assert!(!row.get::<_, Uuid>(0).is_nil());
    assert_eq!(row.get::<_, i64>(1), grant["generation"].as_i64().unwrap());
    assert_eq!((row.get::<_, Uuid>(2), row.get::<_, Uuid>(3)), (job, pod));
    assert_eq!(row.get::<_, Value>(4), checkout);
    assert!(row.get::<_, bool>(5) && row.get::<_, bool>(6));
    tx.rollback().await.unwrap();
}

/// An actual supervisor transaction can persist a bound OOM once. Roll back the
/// fixture transaction so ordinary writer settlement can independently reuse the lease.
async fn exercise_oom_stop(
    cluster: &DisposablePostgresCluster,
    lease: Uuid,
    job: Uuid,
    pod: Uuid,
    evidence: &serde_json::Value,
) {
    use serde_json::json;
    let record = "SELECT forge_workspace_supervisor_api.record_oom($1,$2,$3,$4)";
    let mut client = cluster.connect("forge_workspace_supervisor").await.unwrap();
    let tx = client.transaction().await.unwrap();
    let mut oom = evidence.clone();
    oom["outcome"] = json!({"status":"oom_killed"});
    oom["pod"]["status"]["phase"] = json!("Failed");
    oom["pod"]["status"]["containerStatuses"][0]["state"]["terminated"] = json!({
        "exitCode":137,"reason":"OOMKilled","finishedAt":"2026-12-05T07:01:00Z"
    });
    let attempt = async |obs: &serde_json::Value| -> bool {
        tx.query_one(record, &[&lease, &job, &pod, obs])
            .await
            .unwrap()
            .get(0)
    };
    for (field, val) in [
        ("/pod/metadata/uid", json!(Uuid::new_v4())),
        (
            "/pod/status/containerStatuses/0/state/terminated/exitCode",
            json!(0),
        ),
        (
            "/pod/status/containerStatuses/0/state/terminated/reason",
            json!("Error"),
        ),
        ("/pod/status/phase", json!("Unknown")),
        (
            "/pod/status/containerStatuses/0/state",
            json!({"running":{}}),
        ),
    ] {
        let mut rejected = oom.clone();
        *rejected.pointer_mut(field).unwrap() = val;
        assert!(!attempt(&rejected).await, "{field}");
    }
    assert!(attempt(&oom).await);
    assert!(attempt(&oom).await);
    let mut changed = oom.clone();
    changed["pod"]["status"]["reason"] = json!("Evicted");
    assert!(!attempt(&changed).await);
    assert!(tx
        .query(
            "SELECT * FROM forge_workspace_supervisor_api.pending() WHERE lease=$1",
            &[&lease]
        )
        .await
        .unwrap()
        .is_empty());
    tx.rollback().await.unwrap();
}

/// Exercise deadline crossing, concurrent watchers, and refusal of a replaced Pod against PG16.
async fn observe_stall(cluster: &DisposablePostgresCluster, lease: Uuid, job: Uuid, pod: Uuid) {
    let admin = cluster.connect("postgres").await.unwrap();
    let first = cluster.connect("forge_workspace_supervisor").await.unwrap();
    let second = cluster.connect("forge_workspace_supervisor").await.unwrap();
    let query = "SELECT forge_workspace_supervisor_api.probe($1,$2,$3,$4)";
    let probe = async |client: &tokio_postgres::Client, uid: Uuid, unknown: bool| -> String {
        client
            .query_one(query, &[&lease, &job, &uid, &unknown])
            .await
            .unwrap()
            .get(0)
    };
    assert_eq!(probe(&first, Uuid::new_v4(), true).await, "fenced");
    assert_eq!(probe(&first, pod, true).await, "tracking");
    assert_eq!(probe(&first, pod, false).await, "observed");
    assert_eq!(probe(&first, pod, true).await, "tracking");
    admin.execute("UPDATE forge_workspace_supervisor_api.workspace_observation_gaps SET unknown_since=clock_timestamp()-interval '4 minutes' WHERE lease=$1",&[&lease]).await.unwrap();
    assert_eq!(probe(&first, pod, true).await, "tracking");
    admin.execute("UPDATE forge_workspace_supervisor_api.workspace_observation_gaps SET unknown_since=clock_timestamp()-interval '6 minutes' WHERE lease=$1",&[&lease]).await.unwrap();
    let (one, two) =
        futures_util::future::join(probe(&first, pod, true), probe(&second, pod, true)).await;
    let mut replies = [one, two];
    replies.sort();
    assert_eq!(replies, ["already_alerted", "new_alert"]);
    assert_eq!(probe(&first, pod, true).await, "already_alerted");
    let stored=admin.query_one("SELECT owner_id,agent,job_uid,pod_uid,recovered_at IS NULL FROM forge_workspace_supervisor_api.workspace_stall_dead_letters WHERE lease=$1",&[&lease]).await.unwrap();
    assert_eq!(stored.get::<_, String>(0), "mission-control");
    assert_eq!(stored.get::<_, String>(1), "agy");
    assert_eq!(stored.get::<_, Uuid>(2), job);
    assert_eq!(stored.get::<_, Uuid>(3), pod);
    assert!(stored.get::<_, bool>(4));
    assert!(first
        .query_one(
            "SELECT 1 FROM forge_workspace_supervisor_api.pending() WHERE lease=$1",
            &[&lease]
        )
        .await
        .is_ok());
}

fn exercise_workspace_relay(
    cluster: &DisposablePostgresCluster,
    rt: &tokio::runtime::Runtime,
    config: &PgConfig,
) {
    use forge_postgres::jetstream_outbox::PgOutbox;
    use forge_work::event_delivery::{
        OutboxRequest, OutboxResponse, PublishReceipt, WORKSPACE_STREAM,
    };
    let make_relay = || {
        PgOutbox::new(PgConfig {
            user: "forge_event_relay".into(),
            ..config.clone()
        })
        .workspace_wakeups()
    };
    rt.block_on(cluster.admin_exec(&["INSERT INTO forge_agent.jetstream_relay_owners(owner_id) VALUES ('mission-control') ON CONFLICT DO NOTHING"],false)).unwrap();
    let publisher = make_relay();
    let competitor = make_relay();
    let pending = OutboxRequest::Pending { limit: 16 };
    let OutboxResponse::Pending(events) = publisher.execute(pending.clone()).unwrap() else {
        panic!("expected merge hints")
    };
    assert_eq!(events.len(), 4);
    assert_eq!(
        competitor.execute(pending.clone()).unwrap(),
        OutboxResponse::Pending(vec![])
    );
    let wake = &events[0];
    let confirm = |stream: &str, sequence| OutboxRequest::Confirm {
        event_id: wake.event_id,
        receipt: PublishReceipt {
            stream: stream.into(),
            sequence,
        },
    };
    assert!(competitor.execute(confirm(WORKSPACE_STREAM, 12)).is_err());
    assert!(publisher.execute(confirm("FORGE_RELEASES", 12)).is_err());
    assert_eq!(
        publisher.execute(confirm(WORKSPACE_STREAM, 12)).unwrap(),
        OutboxResponse::Confirmed
    );
    assert_eq!(
        publisher.execute(confirm(WORKSPACE_STREAM, 12)).unwrap(),
        OutboxResponse::Confirmed
    );
    assert!(publisher.execute(confirm(WORKSPACE_STREAM, 13)).is_err());
    let OutboxResponse::Pending(rest) = publisher.execute(pending).unwrap() else {
        panic!("expected remaining hints")
    };
    assert_eq!(rest.len(), 3);
    assert!(rest.iter().all(|e| e.event_id != wake.event_id));
}
