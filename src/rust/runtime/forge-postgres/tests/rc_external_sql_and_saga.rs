//! Release-Candidate external SQL catalog, ACL/RLS, DB saga, and Slice 2B `PgKernelStore` /
//! `PgKernelOutbox` dual-write parity tests driven by `DbTestDriver` and `ConsumerDoubleHarness`.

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
use forge_work::kernel::{OrchestrationStatus, PUBLICATION_MERGE_QUEUE};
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
    driver.isolate_relay_owner().expect("isolate relay owner");

    let catalog = driver
        .verify_catalog_acls_and_rls()
        .expect("verify SQL catalog, managed role admissions, ACLs, and RLS");
    assert!(catalog.max_migration_version >= 83);
    assert_eq!(catalog.forge_agent_base_tables, 67);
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
        .grant_worker("muse-primary", &["plan", "implement"])
        .expect("grant muse-primary");
    driver
        .advertise_worker(worker_id, incarnation, "grok-primary", &base_rev)
        .expect("advertise grok-primary");
    driver
        .advertise_worker(worker_id, incarnation, "muse-primary", &base_rev)
        .expect("advertise muse-primary");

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
    )
    .with_kernel_assertions(true);

    // 1. Submit -> replay -> dual relay (PgKernelOutbox + PgOutbox Nats-Msg-Id dedup) ->
    //    TaskConsumerDouble -> ReviewConsumerDouble (finding) -> Repair -> Approve -> Publication,
    //    verifying PgKernelStore dual-write parity and artifact SHA-256 digests at every step.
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

    let admitted_lineage = driver
        .assert_dual_write_parity(task.task_id)
        .expect("dual-write parity on Submit");
    assert_eq!(admitted_lineage.head.status, OrchestrationStatus::Queued);
    assert_eq!(admitted_lineage.events.len(), 1);
    assert_eq!(admitted_lineage.events[0].node_name, "coding.admitted");
    assert_eq!(admitted_lineage.unpruned_kernel_outbox_rows, 1);

    let submit_relay = driver
        .pump_dual_task_outbox(broker.clone(), 16)
        .expect("pump dual outbox on Submit");
    assert_eq!(submit_relay.kernel_published, 1);
    assert_eq!(submit_relay.legacy_published, 1);
    assert!(submit_relay.kernel_pruned >= 1);
    // M66 retains confirmed legacy jetstream_outbox rows for 30 days while PgKernelOutbox prunes immediately.
    assert_eq!(submit_relay.legacy_pruned, 0);
    assert_eq!(
        driver
            .inspect_kernel_lineage(task.task_id)
            .unwrap()
            .unpruned_kernel_outbox_rows,
        0
    );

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
        .expect("pulled deduplicated task 1");
    let review1_id = step1.review_id.expect("queued review 1");
    driver
        .assert_dual_write_parity(task.task_id)
        .expect("parity after worker publish 1");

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
    driver
        .assert_dual_write_parity(task.task_id)
        .expect("parity after review 1 findings");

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
    let repair_queued = driver
        .assert_dual_write_parity(repair_task_id)
        .expect("parity after decide_review_repair");
    assert_eq!(repair_queued.head.status, OrchestrationStatus::Queued);
    assert_eq!(repair_queued.head.current_stage, "repair");

    let repair_relay = driver
        .pump_dual_task_outbox(broker.clone(), 16)
        .expect("pump dual outbox on Repair");
    assert_eq!(repair_relay.kernel_published, 1);
    assert_eq!(repair_relay.legacy_published, 1);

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

    // Finding 5 fix aligns repair kernel sub_event_id with legacy resumed event_id, so
    // MemoryBrokerDouble must deduplicate PgKernelOutbox + PgOutbox onto a single delivery.
    consumers.script_task("grok-primary", TaskDirective::ExpectResolved);
    assert!(
        consumers
            .step_task("grok-primary")
            .expect("verify deduplicated repair wakeup")
            .is_none(),
        "MemoryBrokerDouble must deduplicate matching repair Nats-Msg-Id from PgKernelOutbox and PgOutbox"
    );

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
    let approved_lineage = driver
        .assert_dual_write_parity(repair_task_id)
        .expect("parity after decide_review_approve");
    assert_eq!(approved_lineage.head.status, OrchestrationStatus::Queued);
    assert_eq!(
        approved_lineage.head.assigned_queue.as_deref(),
        Some(PUBLICATION_MERGE_QUEUE)
    );
    assert_eq!(approved_lineage.children.len(), 2);
    assert!(approved_lineage.verified_artifact_shas.len() >= 4);

    let pub_job = consumers
        .claim_publication()
        .expect("claim_publication")
        .expect("queued publication job");
    assert_eq!(pub_job["task_id"], repair_task_id.to_string());
    let read_back = driver
        .read_attempt_result(repair_task_id, attempt2.attempt_id)
        .expect("read repaired result");
    assert!(read_back.contains("resolving rc-db-finding-1"));

    // 2. Mid-flight cancel + duplicate resolved delivery settlement with kernel parity.
    let cancel_task = driver
        .submit_task("plan", "grok-primary", &base_rev, "rc-db-cancel-1", false)
        .expect("submit plan task");
    let cancel_relay = driver.pump_dual_task_outbox(broker.clone(), 16).unwrap();
    assert_eq!(cancel_relay.kernel_published, 1);
    assert_eq!(cancel_relay.legacy_published, 1);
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
    let cancelled_lineage = driver
        .assert_dual_write_parity(cancel_task.task_id)
        .expect("parity after cancel settlement");
    assert_eq!(
        cancelled_lineage.head.status,
        OrchestrationStatus::Cancelled
    );

    // Inject post-settlement duplicate wakeup and prove ExpectResolved ACKs with 0 kernel drift.
    let cancel_event = driver
        .task_event_id(cancel_task.task_id, 1)
        .expect("queued event for cancelled task");
    let duplicate = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: cancel_event,
        kind: DeliveryKind::TaskDispatch {
            task_id: cancel_task.task_id,
            profile: "grok-primary".into(),
        },
    };
    // A new broker id carrying the original dispatch. The duplicate window would
    // drop the same Nats-Msg-Id; claim still resolves because the task is not queued.
    broker
        .publish_raw(
            duplicate.stream(),
            &duplicate.subject(),
            &Uuid::new_v4().to_string(),
            duplicate.to_payload().expect("duplicate wakeup payload"),
        )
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
    let poison_relay = driver.pump_dual_task_outbox(broker.clone(), 16).unwrap();
    assert_eq!(poison_relay.kernel_published, 1);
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

    // 5. Slice 2B PeerReview handoff -> RetryInfrastructure child spawn -> Escalate lineage.
    let esc_task = driver
        .submit_task("implement", "muse-primary", &base_rev, "rc-db-esc-1", false)
        .expect("submit muse-primary task");
    driver.pump_dual_task_outbox(broker.clone(), 16).unwrap();
    consumers.script_task(
        "muse-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Muse implementation awaiting review".into(),
            workspace_digest: "3".repeat(64),
            queue_review: true,
        },
    );
    let esc_step = consumers.step_task("muse-primary").unwrap().unwrap();
    let esc_rev1 = esc_step.review_id.unwrap();

    consumers.script_review(ReviewDirective::ReportHandoff {
        base_revision: base_rev.clone(),
        candidate_commit: "a".repeat(40),
        workspace_digest: "3".repeat(64),
        summary: "Transient runner flake during local review".into(),
    });
    let handoff_rec = consumers.step_review().unwrap().unwrap();
    assert_eq!(handoff_rec.status, "handoff");

    let rev_before_retry = driver.inspect_task(esc_task.task_id).unwrap().revision;
    let esc_rev2 = driver
        .decide_review_retry_infra(
            esc_task.task_id,
            rev_before_retry,
            esc_rev1,
            "muse-primary",
            "rc-db-retry-infra-1",
        )
        .expect("retry_infrastructure spawns successor review");
    assert_ne!(esc_rev2, esc_rev1);
    let after_retry = driver.assert_dual_write_parity(esc_task.task_id).unwrap();
    assert_eq!(after_retry.children.len(), 2);

    consumers.script_review(ReviewDirective::ReportFindings {
        base_revision: base_rev,
        candidate_commit: "a".repeat(40),
        workspace_digest: "3".repeat(64),
        findings: vec![json!({
            "finding_id": "rc-esc-f1",
            "category": "source",
            "summary": "Requires human architectural sign-off",
            "status": "open"
        })],
    });
    let second_rev = consumers.step_review().unwrap().unwrap();
    assert_eq!(second_rev.review_id, esc_rev2);

    let rev_before_esc = driver.inspect_task(esc_task.task_id).unwrap().revision;
    driver
        .decide_review_escalate(
            esc_task.task_id,
            rev_before_esc,
            esc_rev2,
            "muse-primary",
            "rc-db-escalate-1",
        )
        .expect("escalate task after review 2");
    let escalated = driver.assert_dual_write_parity(esc_task.task_id).unwrap();
    assert_eq!(escalated.head.status, OrchestrationStatus::Escalated);
    assert_eq!(escalated.children.len(), 2);
    assert_eq!(escalated.verified_artifact_shas.len(), 3);

    // 6. Exercise `0083`/`0084` `PgKernelStore` ReleasePromotion FSM and outbox saga.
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
