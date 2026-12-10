//! Release-Candidate external SQL catalog, ACL/RLS, and DB saga smoke tests driven by
//! `DbTestDriver` and `ConsumerDoubleHarness` (`MemoryBrokerDouble`).

#[cfg(feature = "test-doubles")]
use forge_core::io_client::IoClient;
#[cfg(feature = "test-doubles")]
use forge_postgres::boot::rc_consumer_harness::{
    BroadcastDirective, ConsumerDoubleHarness, MemoryBrokerDouble, ReviewDirective, TaskDirective,
    TranscriptDisposition,
};
#[cfg(feature = "test-doubles")]
use forge_postgres::boot::rc_db_driver::{DbTestDriver, RcSmokeTarget};
#[cfg(feature = "test-doubles")]
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION};
#[cfg(feature = "test-doubles")]
use serde_json::json;
#[cfg(feature = "test-doubles")]
use std::time::Duration;
#[cfg(feature = "test-doubles")]
use uuid::Uuid;

#[cfg(feature = "test-doubles")]
fn execute_full_db_driver_and_consumer_double_suite(base_target: &RcSmokeTarget) {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let target = base_target.with_owner(format!("{}-db-{suffix}", base_target.owner));
    let driver = DbTestDriver::connect(target.clone()).expect("connect DbTestDriver");

    let catalog = driver
        .verify_catalog_acls_and_rls()
        .expect("verify SQL catalog, managed role admissions, ACLs, and RLS");
    assert!(catalog.max_migration_version >= 83);
    assert_eq!(catalog.forge_agent_base_tables, 66);
    assert_eq!(catalog.forge_kernel_tables, 7);
    assert_eq!(catalog.admitted_roles.len(), 6);

    let base_rev = "d".repeat(40);
    let worker_id = "rc-mem-double-worker";
    let incarnation = Uuid::new_v4();
    driver
        .grant_worker("grok-primary", &["plan", "implement"])
        .expect("grant grok-primary");
    driver
        .grant_worker("codex-primary", &["review", "implement"])
        .expect("grant codex-primary");
    driver
        .advertise_worker(worker_id, incarnation, "grok-primary", &base_rev)
        .expect("advertise grok-primary");

    let broker = MemoryBrokerDouble::new(
        2,
        vec!["codex".into(), "grok".into()],
        vec!["portal".into(), "pg-proxy".into()],
    );
    let mut consumers = ConsumerDoubleHarness::with_memory_broker(
        Some(target),
        broker.clone(),
        worker_id,
        incarnation,
    );

    // 1. Submit -> replay -> relay to MemoryBrokerDouble -> TaskConsumerDouble ->
    //    ReviewConsumerDouble (finding) -> Repair -> TaskConsumerDouble -> Approve -> Publication.
    let task = driver
        .submit_task("implement", "grok-primary", &base_rev, "rc-db-idem-1", true)
        .expect("submit implement task");
    assert_eq!(task.http_status, 202);
    assert_eq!(task.status, "queued");
    let replay = driver
        .submit_task("implement", "grok-primary", &base_rev, "rc-db-idem-1", true)
        .expect("replay submit");
    assert_eq!(replay.task_id, task.task_id);
    assert_eq!(replay.revision, 1);

    assert_eq!(driver.pump_task_outbox(broker.clone(), 16).unwrap(), 1);
    assert!(driver.prune_confirmed_task_outbox(16).unwrap() >= 1);

    consumers.script_task(
        "grok-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Attempt 1 output from ConsumerDoubleHarness".into(),
            workspace_digest: "1".repeat(64),
            queue_review: true,
        },
    );
    let step1 = consumers
        .step_task("grok-primary")
        .expect("step_task 1")
        .expect("pulled task 1");
    let review1_id = step1.review_id.expect("queued review 1");

    let finding = json!({
        "finding_id": "rc-db-finding-1",
        "category": "source",
        "summary": "Verify repair round-trip through ConsumerDoubleHarness",
        "status": "open"
    });
    consumers.script_review(ReviewDirective::ReportFindings {
        base_revision: base_rev.clone(),
        candidate_commit: "b".repeat(40),
        workspace_digest: "1".repeat(64),
        findings: vec![finding.clone()],
    });
    let rev1 = consumers
        .step_review()
        .expect("step_review 1")
        .expect("review 1 receipt");
    assert_eq!(rev1.review_id, review1_id);

    let snap_before_repair = driver.inspect_task(task.task_id).unwrap();
    let repair_task_id = driver
        .decide_review_repair(
            task.task_id,
            snap_before_repair.revision,
            review1_id,
            "grok-primary",
            "rc-db-repair-1",
            finding,
        )
        .expect("schedule repair task");

    assert_eq!(driver.pump_task_outbox(broker.clone(), 16).unwrap(), 1);
    consumers.script_task(
        "grok-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Attempt 2 repaired output resolving rc-db-finding-1".into(),
            workspace_digest: "2".repeat(64),
            queue_review: true,
        },
    );
    let step2 = consumers
        .step_task("grok-primary")
        .expect("step_task 2")
        .expect("pulled repair task");
    let attempt2 = step2.claim.expect("attempt 2 claim");
    let review2_id = step2.review_id.expect("queued review 2");

    consumers.script_review(ReviewDirective::ApproveClean {
        base_revision: base_rev.clone(),
        candidate_commit: "c".repeat(40),
        workspace_digest: "2".repeat(64),
    });
    let rev2 = consumers
        .step_review()
        .expect("step_review 2")
        .expect("review 2 receipt");
    assert_eq!(rev2.review_id, review2_id);

    let snap_before_approve = driver.inspect_task(repair_task_id).unwrap();
    driver
        .decide_review_approve(
            repair_task_id,
            snap_before_approve.revision,
            review2_id,
            "grok-primary",
            "rc-db-approve-2",
        )
        .expect("approve repair review");

    let pub_job = consumers
        .claim_publication()
        .expect("claim_publication")
        .expect("queued publication job");
    assert_eq!(pub_job["task_id"], repair_task_id.to_string());
    let read_back = driver
        .read_attempt_result(repair_task_id, attempt2.attempt_id)
        .expect("read repaired result");
    assert!(read_back.contains("resolving rc-db-finding-1"));

    // 2. Mid-flight cancel + duplicate resolved delivery settlement.
    let cancel_task = driver
        .submit_task("plan", "grok-primary", &base_rev, "rc-db-cancel-1", false)
        .expect("submit plan task");
    assert_eq!(driver.pump_task_outbox(broker.clone(), 16).unwrap(), 1);
    consumers.script_task("grok-primary", TaskDirective::ClaimOnly);
    let running = consumers
        .step_task("grok-primary")
        .unwrap()
        .unwrap()
        .claim
        .unwrap();
    let running_snap = driver.inspect_task(cancel_task.task_id).unwrap();
    assert_eq!(
        driver
            .cancel_task(
                cancel_task.task_id,
                running_snap.revision,
                "rc-db-cancel-op-1"
            )
            .unwrap(),
        "cancel_requested"
    );
    consumers
        .settle_cancelled(&running)
        .expect("settle cancelled claim");
    assert_eq!(
        driver.inspect_task(cancel_task.task_id).unwrap().status,
        "cancelled"
    );

    // Inject post-settlement duplicate wakeup and prove ExpectResolved ACKs with 0 new attempts.
    broker
        .execute(DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            kind: DeliveryKind::TaskDispatch {
                task_id: cancel_task.task_id,
                profile: "grok-primary".into(),
            },
        })
        .unwrap();
    consumers.script_task("grok-primary", TaskDirective::ExpectResolved);
    let resolved = consumers.step_task("grok-primary").unwrap().unwrap();
    assert_eq!(resolved.disposition, TranscriptDisposition::ResolvedNoOp);
    assert_eq!(
        driver
            .inspect_task(cancel_task.task_id)
            .unwrap()
            .attempt_count,
        1
    );

    // 3. Poison max_deliver exhaustion -> consume_advisory -> task_delivery_alerts row.
    let poison_task = driver
        .submit_task("plan", "grok-primary", &base_rev, "rc-db-poison-1", false)
        .expect("submit poison task");
    assert_eq!(driver.pump_task_outbox(broker.clone(), 16).unwrap(), 1);
    for _ in 0..2 {
        consumers.script_task(
            "grok-primary",
            TaskDirective::NakForPoisonExhaustion {
                retry_after: Duration::from_millis(25),
            },
        );
        consumers.step_task("grok-primary").unwrap().unwrap();
    }
    driver
        .pump_delivery_advisory(&broker)
        .expect("record max_deliver advisory in Postgres");
    assert_eq!(
        driver
            .inspect_task(poison_task.task_id)
            .unwrap()
            .delivery_alerts,
        1
    );

    // 4. Workspace merge wakeup trigger -> workspace outbox -> BroadcastConsumerDouble DB turn.
    let merge_sha = "e".repeat(40);
    driver
        .seed_post_merge_workspace_wakeup(repair_task_id, &merge_sha)
        .expect("seed post_merge_verifications");
    assert!(driver.pump_workspace_outbox(broker.clone(), 16).unwrap() >= 1);
    for agent in ["codex", "grok"] {
        consumers.script_workspace(
            agent,
            BroadcastDirective::AcquireWorkspaceTargetAndAck {
                expected_revision: merge_sha.clone(),
            },
        );
        assert!(consumers.step_workspace(agent).unwrap().is_some());
    }

    // 5. Exercise `0083`/`0084` `PgKernelStore` ReleasePromotion FSM and outbox saga.
    driver
        .run_kernel_release_promotion_saga()
        .expect("kernel ReleasePromotion saga");
}

#[test]
fn rc_external_db_driver_and_memory_consumer_harness_suite() {
    #[cfg(feature = "test-doubles")]
    {
        let Some(target) = RcSmokeTarget::from_env_fail_closed() else {
            return;
        };
        execute_full_db_driver_and_consumer_double_suite(&target);
    }
    // Driver modules are linked only with `test-doubles`. The case stays in this
    // binary either way and uses the same unset-env skip as `from_env_fail_closed`.
    #[cfg(not(feature = "test-doubles"))]
    {
        let enabled = std::env::var("FORGE_RC_SMOKE").unwrap_or_default();
        match enabled.as_str() {
            "" | "0" | "false" => {}
            "1" | "true" => panic!(
                "FORGE_RC_SMOKE=1 requires --features test-doubles to run the external SQL suite"
            ),
            other => panic!("FORGE_RC_SMOKE must be 0 or 1 (received `{other}`)"),
        }
    }
}

#[cfg(all(feature = "pg-fixture", feature = "test-doubles"))]
#[test]
fn rc_driver_and_memory_consumer_harness_pass_on_local_disposable_pg16() {
    if std::env::var("FORGE_RC_SMOKE").ok().as_deref() == Some("1") {
        return;
    }
    if !forge_postgres::pg_fixture::pg16_available() {
        return;
    }
    let cluster = forge_postgres::pg_fixture::DisposablePostgresCluster::start()
        .expect("start disposable PG16");
    let target = RcSmokeTarget {
        socket_dir: cluster.root.to_string_lossy().into_owned(),
        port: 5432,
        dbname: "forge_agent".into(),
        owner: "rc-local-driver".into(),
    };
    execute_full_db_driver_and_consumer_double_suite(&target);
}
