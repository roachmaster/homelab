//! Release-Candidate external NATS 2.15.3 JetStream + PostgreSQL 16 closed-loop tests
//! driven by `DbTestDriver`, `BrokerHarness`, `LiveNatsConsumerHarness`, and Slice 2B
//! `PgKernelStore` / `PgKernelOutbox` dual-write parity verifiers.
//!
//! Exercises all five production broker/database loops against real sidecars:
//! 1. Dual DB `OutboxRelay` (`PgKernelOutbox` + `PgOutbox` `Nats-Msg-Id` deduplication) ->
//!    NATS `FORGE_TASKS` -> `LiveNatsConsumerHarness` -> review/repair/approve -> publication.
//! 2. Direct NATS payload injection (`broker.publish_direct`), `Nats-Msg-Id` deduplication,
//!    `+WPI` (`InProgress`) + `-NAK` redelivery, mid-flight cancel, and `Resolved` ACK parity.
//! 3. Poison message `max_deliver` exhaustion -> NATS `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES`
//!    -> `consume_advisory` -> `forge_agent.task_delivery_alerts` durable dead-letter row.
//! 4. Post-merge DB trigger -> `FORGE_WORKSPACES` (`workspace-codex`, `workspace-grok`) DB
//!    target observation, `FORGE_RELEASES` (`release-portal`, `release-pg-proxy`) fan-out with
//!    `NakOnceThenAck` redelivery, and negative NATS server ACL rejection checks.
//! 5. Slice 2B live NATS dual-relay `Nats-Msg-Id` deduplication, `PeerReview` `ReportHandoff` ->
//!    `RetryInfrastructure` child spawn -> `ReportFindings` -> `Escalate` kernel lineage & SHA-256.

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_clients::jetstream::{PublishRequest, TASK_STREAM};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_postgres::boot::rc_consumer_harness::{
    BroadcastDirective, ReviewDirective, TaskDirective, TranscriptDisposition,
};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_postgres::boot::rc_db_driver::{DbTestDriver, RcSmokeTarget};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_postgres::boot::rc_nats_harness::{BrokerHarness, LiveNatsConsumerHarness, RcNatsConfig};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use forge_work::kernel::{OrchestrationStatus, PUBLICATION_MERGE_QUEUE};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use serde_json::json;
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use std::sync::{Mutex, MutexGuard};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use std::thread;
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use std::time::{Duration, Instant};
#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
use uuid::Uuid;

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
static LIVE_BROKER_LOCK: Mutex<()> = Mutex::new(());

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn acquire_broker_lock() -> MutexGuard<'static, ()> {
    LIVE_BROKER_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn setup_live_rc_env(
    scope_tag: &str,
) -> Option<(DbTestDriver, BrokerHarness, LiveNatsConsumerHarness, String)> {
    let pg_base = RcSmokeTarget::from_env_fail_closed()?;
    let nats_cfg = RcNatsConfig::from_env_fail_closed()
        .unwrap_or_else(|| panic!("FORGE_RC_SMOKE=1 in NATS suite requires FORGE_RC_NATS_SMOKE=1"));
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let pg_target = pg_base.with_owner(format!("{}-{scope_tag}-{suffix}", pg_base.owner));
    let db = DbTestDriver::connect(pg_target).expect("connect DbTestDriver");
    db.isolate_relay_owner()
        .expect("isolate active relay owner");
    let broker =
        BrokerHarness::connect_and_configure(nats_cfg).expect("configure NATS JetStream topology");
    assert_eq!(broker.report.task_consumers, 5);
    assert_eq!(broker.report.release_consumers, 5);
    assert_eq!(broker.report.workspace_consumers, 4);

    let base_rev = "d".repeat(40);
    let worker_id = format!("rc-nats-double-{scope_tag}");
    let incarnation = Uuid::new_v4();
    db.grant_worker("grok-primary", &["plan", "implement"])
        .expect("grant grok-primary");
    db.grant_worker("codex-primary", &["plan", "implement", "review"])
        .expect("grant codex-primary");
    db.grant_worker("muse-primary", &["plan", "implement"])
        .expect("grant muse-primary");
    db.advertise_worker(&worker_id, incarnation, "grok-primary", &base_rev)
        .expect("advertise grok-primary");
    db.advertise_worker(&worker_id, incarnation, "codex-primary", &base_rev)
        .expect("advertise codex-primary");
    db.advertise_worker(&worker_id, incarnation, "muse-primary", &base_rev)
        .expect("advertise muse-primary");

    let consumers = LiveNatsConsumerHarness::connect(&db, &broker, worker_id, incarnation)
        .expect("connect LiveNatsConsumerHarness")
        .with_kernel_assertions(true);
    Some((db, broker, consumers, base_rev))
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn rc_nats_01_outbox_to_nats_to_consumer_double_repair_approve_and_publication_roundtrip_body() {
    let _serial = acquire_broker_lock();
    let Some((db, broker, mut consumers, base_rev)) = setup_live_rc_env("flow1") else {
        return;
    };

    let task = db
        .submit_task(
            "implement",
            "grok-primary",
            &base_rev,
            "rc-nats-submit-1",
            true,
        )
        .expect("submit implement task");
    db.assert_dual_write_parity(task.task_id)
        .expect("kernel parity after live Submit");

    let dual_submit = db
        .pump_dual_task_outbox(broker.publisher_adapter(), 16)
        .expect("pump dual outbox to live NATS");
    assert_eq!(dual_submit.kernel_published, 1);
    assert_eq!(dual_submit.legacy_published, 1);
    assert!(dual_submit.kernel_pruned >= 1);
    // M66 retains confirmed legacy jetstream_outbox rows for 30 days (verified below via
    // published_outbox_sequences.len() == 1), while PgKernelOutbox prunes immediately.
    assert_eq!(dual_submit.legacy_pruned, 0);

    let snap_published = db.inspect_task(task.task_id).unwrap();
    assert_eq!(snap_published.published_outbox_sequences.len(), 1);
    assert_eq!(
        db.inspect_kernel_lineage(task.task_id)
            .unwrap()
            .unpruned_kernel_outbox_rows,
        0
    );

    consumers.script_task(
        "grok-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Live NATS attempt 1 result".into(),
            workspace_digest: "1".repeat(64),
            queue_review: true,
        },
    );
    let step1 = consumers
        .step_task(&broker, "grok-primary")
        .expect("step live NATS task 1")
        .expect("pulled deduplicated task 1 from FORGE_TASKS");
    let review1_id = step1.review_id.expect("queued review 1");

    // Confirm real NATS 2.15.3 deduplicated PgKernelOutbox + PgOutbox Submit onto 1 message.
    consumers.script_task("grok-primary", TaskDirective::ExpectResolved);
    assert!(
        consumers
            .step_task(&broker, "grok-primary")
            .unwrap()
            .is_none(),
        "live NATS must deduplicate matching Nats-Msg-Id from PgKernelOutbox and PgOutbox"
    );

    let finding = json!({
        "finding_id": "rc-nats-f1",
        "category": "source",
        "summary": "Exercise second NATS round-trip on scheduled repair task",
        "status": "open"
    });
    consumers.script_review(ReviewDirective::ReportFindings {
        base_revision: base_rev.clone(),
        candidate_commit: "b".repeat(40),
        workspace_digest: "1".repeat(64),
        findings: vec![finding.clone()],
    });
    let rev1 = consumers.step_review().unwrap().unwrap();
    assert_eq!(rev1.review_id, review1_id);
    db.assert_dual_write_parity(task.task_id)
        .expect("kernel parity after live review 1");

    let rev_before = db.inspect_task(task.task_id).unwrap().revision;
    let repair_task_id = db
        .decide_review_repair(
            task.task_id,
            rev_before,
            review1_id,
            "grok-primary",
            "rc-nats-repair-1",
            finding,
        )
        .expect("schedule repair task");
    db.assert_dual_write_parity(repair_task_id)
        .expect("kernel parity after decide_review_repair");

    let dual_repair = db
        .pump_dual_task_outbox(broker.publisher_adapter(), 16)
        .expect("pump dual repair wakeup to live NATS");
    assert_eq!(dual_repair.kernel_published, 1);
    assert_eq!(dual_repair.legacy_published, 1);

    consumers.script_task(
        "grok-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Live NATS attempt 2 repaired result".into(),
            workspace_digest: "2".repeat(64),
            queue_review: true,
        },
    );
    let step2 = consumers
        .step_task(&broker, "grok-primary")
        .expect("step live NATS repair task")
        .expect("pulled repair task from FORGE_TASKS");
    let attempt2 = step2.claim.unwrap();
    let review2_id = step2.review_id.unwrap();

    // Finding 5 fix aligns repair kernel sub_event_id with legacy resumed event_id, so live NATS
    // must deduplicate PgKernelOutbox + PgOutbox onto a single repair delivery.
    consumers.script_task("grok-primary", TaskDirective::ExpectResolved);
    assert!(
        consumers
            .step_task(&broker, "grok-primary")
            .expect("verify deduplicated live repair wakeup")
            .is_none(),
        "live NATS must deduplicate matching repair Nats-Msg-Id from PgKernelOutbox and PgOutbox"
    );

    consumers.script_review(ReviewDirective::ApproveClean {
        base_revision: base_rev,
        candidate_commit: "c".repeat(40),
        workspace_digest: "2".repeat(64),
    });
    consumers.step_review().unwrap().unwrap();

    let approve_rev = db.inspect_task(repair_task_id).unwrap().revision;
    db.decide_review_approve(
        repair_task_id,
        approve_rev,
        review2_id,
        "grok-primary",
        "rc-nats-approve-2",
    )
    .expect("approve repaired review");
    let approved_kernel = db
        .assert_dual_write_parity(repair_task_id)
        .expect("kernel parity after live approve");
    assert_eq!(approved_kernel.head.status, OrchestrationStatus::Queued);
    assert_eq!(
        approved_kernel.head.assigned_queue.as_deref(),
        Some(PUBLICATION_MERGE_QUEUE)
    );
    assert_eq!(approved_kernel.children.len(), 2);

    let pub_job = consumers
        .claim_publication()
        .unwrap()
        .expect("queued publication job");
    assert_eq!(pub_job["task_id"], repair_task_id.to_string());
    assert!(db
        .read_attempt_result(repair_task_id, attempt2.attempt_id)
        .unwrap()
        .contains("repaired result"));
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn rc_nats_02_direct_nats_payload_injection_dedup_inprogress_cancel_and_resolved_ack_body() {
    let _serial = acquire_broker_lock();
    let Some((db, broker, mut consumers, base_rev)) = setup_live_rc_env("flow2") else {
        return;
    };

    let task = db
        .submit_task(
            "plan",
            "codex-primary",
            &base_rev,
            "rc-nats-direct-1",
            false,
        )
        .expect("submit plan task on codex-primary");

    let mut admin =
        forge_postgres::PgSession::connect(db.target().role_config("postgres")).unwrap();
    let event_id: Uuid = admin
        .call_scalar(
            "SELECT event_id FROM forge_agent.coding_events \
             WHERE owner_id = $1 AND task_id = $2 AND sequence = 1",
            &[&db.owner(), &task.task_id],
        )
        .unwrap()
        .expect("task event_id");

    let direct_event = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id: task.task_id,
            profile: "codex-primary".into(),
        },
    };
    let raw_req = PublishRequest {
        stream: TASK_STREAM.into(),
        subject: direct_event.subject(),
        message_id: event_id.to_string(),
        payload: direct_event.to_payload().unwrap(),
    };
    let r1 = broker
        .publish_direct(raw_req.clone())
        .expect("inject direct NATS payload 1");
    let r2 = broker
        .publish_direct(raw_req)
        .expect("inject duplicate Nats-Msg-Id payload 2");
    assert_eq!(
        r1.sequence, r2.sequence,
        "nats-server 120s duplicate window must deduplicate identical Nats-Msg-Id"
    );

    consumers.script_task(
        "codex-primary",
        TaskDirective::SendInProgressThenNak {
            retry_after: Duration::from_millis(40),
        },
    );
    let first_pull = consumers
        .step_task(&broker, "codex-primary")
        .unwrap()
        .expect("pulled delivery 1");
    assert_eq!(
        first_pull.disposition,
        TranscriptDisposition::InProgressThenNaked
    );

    thread::sleep(Duration::from_millis(60));

    consumers.script_task("codex-primary", TaskDirective::ClaimOnly);
    let claimed = consumers
        .step_task(&broker, "codex-primary")
        .unwrap()
        .expect("pulled redelivered message 2")
        .claim
        .unwrap();
    let rev = db.inspect_task(task.task_id).unwrap().revision;
    assert_eq!(
        db.cancel_task(task.task_id, rev, "rc-nats-cancel-1")
            .unwrap(),
        "cancel_requested"
    );
    consumers
        .settle_cancelled(&claimed)
        .expect("settle cancelled claim in DB");
    let cancelled = db
        .assert_dual_write_parity(task.task_id)
        .expect("kernel parity after live cancel");
    assert_eq!(cancelled.head.status, OrchestrationStatus::Cancelled);

    let settled_notice = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id: task.task_id,
            profile: "codex-primary".into(),
        },
    };
    broker
        .publish_direct(PublishRequest {
            stream: TASK_STREAM.into(),
            subject: settled_notice.subject(),
            message_id: Uuid::new_v4().to_string(),
            payload: settled_notice.to_payload().expect("settled wakeup payload"),
        })
        .expect("publish post-settlement notification");
    consumers.script_task("codex-primary", TaskDirective::ExpectResolved);
    let settled = consumers
        .step_task(&broker, "codex-primary")
        .unwrap()
        .expect("pulled post-settlement notification");
    assert_eq!(settled.disposition, TranscriptDisposition::ResolvedNoOp);
    assert_eq!(db.inspect_task(task.task_id).unwrap().attempt_count, 1);
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn rc_nats_03_poison_nats_delivery_exhausts_max_deliver_into_db_task_delivery_alerts_body() {
    let _serial = acquire_broker_lock();
    let Some((db, broker, mut consumers, base_rev)) = setup_live_rc_env("flow3") else {
        return;
    };

    let poison_task = db
        .submit_task("plan", "grok-primary", &base_rev, "rc-nats-poison-1", false)
        .expect("submit task for dead-letter advisory proof");
    // The alert binds only to an outbox publication: advisory stream_seq must
    // match jetstream_outbox (owner, event, profile, sequence). A direct publish
    // never records that receipt, so the row stays unlinked.
    let poison_relay = db
        .pump_dual_task_outbox(broker.publisher_adapter(), 16)
        .expect("pump poison dispatch through the dual outbox");
    assert_eq!(poison_relay.kernel_published, 1);
    assert_eq!(poison_relay.legacy_published, 1);

    for attempt in 1..=2 {
        consumers.script_task(
            "grok-primary",
            TaskDirective::NakForPoisonExhaustion {
                retry_after: Duration::from_millis(40),
            },
        );
        let step = consumers
            .step_task(&broker, "grok-primary")
            .unwrap()
            .unwrap_or_else(|| panic!("expected poison delivery attempt {attempt}"));
        assert_eq!(step.disposition, TranscriptDisposition::Naked);
        thread::sleep(Duration::from_millis(60));
    }
    // nats-server 2.15 evaluates max_deliver on the next pull
    // (`getNextMsg`), not when the last allowed delivery is NAK'd. That pull
    // publishes `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES` and yields nothing.
    consumers.script_task(
        "grok-primary",
        TaskDirective::NakForPoisonExhaustion {
            retry_after: Duration::from_millis(40),
        },
    );
    assert!(
        consumers
            .step_task(&broker, "grok-primary")
            .expect("pull past max_deliver")
            .is_none(),
        "delivery past max_deliver must not be handed to the worker"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        db.pump_delivery_advisory(&broker.publisher)
            .expect("pump max_deliver advisory");
        if db
            .inspect_task(poison_task.task_id)
            .unwrap()
            .delivery_alerts
            == 1
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for max_deliver advisory to commit into task_delivery_alerts"
        );
        thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(
        db.inspect_task(poison_task.task_id).unwrap().attempt_count,
        0
    );
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn rc_nats_04_workspace_merge_wakeup_release_fanout_and_broker_acl_fences_body() {
    let _serial = acquire_broker_lock();
    let Some((db, broker, mut consumers, base_rev)) = setup_live_rc_env("flow4") else {
        return;
    };

    let anchor = db
        .submit_task("plan", "grok-primary", &base_rev, "rc-nats-ws-1", false)
        .unwrap();
    let merged_main = "e".repeat(40);
    db.seed_post_merge_workspace_wakeup(anchor.task_id, &merged_main)
        .expect("seed post-merge verification");
    assert!(
        db.pump_workspace_outbox(broker.publisher_adapter(), 16)
            .expect("pump workspace outbox to NATS FORGE_WORKSPACES")
            >= 1
    );

    for agent in ["codex", "grok"] {
        consumers.script_workspace(
            agent,
            BroadcastDirective::AcquireWorkspaceTargetAndAck {
                expected_revision: merged_main.clone(),
            },
        );
        let wake = consumers
            .step_workspace(agent)
            .unwrap()
            .unwrap_or_else(|| panic!("expected workspace wakeup on `{agent}`"));
        assert!(matches!(
            wake.kind,
            DeliveryKind::WorkspaceWake { ref project } if project == "homelab"
        ));
    }

    let rel_event = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: Uuid::new_v4(),
        kind: DeliveryKind::ReleaseReady {
            version: "rc-20261210-step2".into(),
            roles: vec!["portal".into(), "pg-proxy".into()],
        },
    };
    broker
        .publish_event(&rel_event)
        .expect("publish ReleaseReady to FORGE_RELEASES");

    consumers.script_release(
        "portal",
        BroadcastDirective::NakOnceThenAck {
            retry_after: Duration::from_millis(40),
        },
    );
    assert_eq!(
        consumers.step_release("portal").unwrap(),
        Some(rel_event.clone())
    );
    thread::sleep(Duration::from_millis(60));
    assert_eq!(
        consumers.step_release("portal").unwrap(),
        Some(rel_event.clone())
    );
    assert_eq!(consumers.step_release("pg-proxy").unwrap(), Some(rel_event));

    consumers
        .verify_broker_acl_fences()
        .expect("verify NATS role ACL fences");
}

#[cfg(all(feature = "test-doubles", feature = "jetstream"))]
fn rc_nats_05_dual_outbox_dedup_review_retry_and_escalation_kernel_lineage_roundtrip_body() {
    let _serial = acquire_broker_lock();
    let Some((db, broker, mut consumers, base_rev)) = setup_live_rc_env("flow5") else {
        return;
    };

    let task = db
        .submit_task(
            "implement",
            "muse-primary",
            &base_rev,
            "rc-nats-s2b-esc-1",
            false,
        )
        .expect("submit implement task on muse-primary");
    let relay_receipt = db
        .pump_dual_task_outbox(broker.publisher_adapter(), 16)
        .expect("pump dual outbox on muse-primary");
    assert_eq!(relay_receipt.kernel_published, 1);
    assert_eq!(relay_receipt.legacy_published, 1);
    assert_eq!(relay_receipt.kernel_pruned, 1);
    // M66 retains confirmed legacy jetstream_outbox rows for 30 days.
    assert_eq!(relay_receipt.legacy_pruned, 0);

    consumers.script_task(
        "muse-primary",
        TaskDirective::ClaimAndComplete {
            result_text: "Live NATS muse candidate awaiting peer review".into(),
            workspace_digest: "5".repeat(64),
            queue_review: true,
        },
    );
    let claimed_turn = consumers
        .step_task(&broker, "muse-primary")
        .expect("step muse-primary over live NATS")
        .expect("pulled deduplicated muse-primary wakeup");
    let rev1_id = claimed_turn.review_id.expect("queued PeerReview 1");

    // Confirm zero duplicate messages remain on FORGE_TASKS.muse-primary.
    consumers.script_task("muse-primary", TaskDirective::ExpectResolved);
    assert!(consumers
        .step_task(&broker, "muse-primary")
        .unwrap()
        .is_none());

    consumers.script_review(ReviewDirective::ReportHandoff {
        base_revision: base_rev.clone(),
        candidate_commit: "a".repeat(40),
        workspace_digest: "5".repeat(64),
        summary: "Transient runner timeout during local review".into(),
    });
    let handoff = consumers.step_review().unwrap().unwrap();
    assert_eq!(handoff.review_id, rev1_id);
    assert_eq!(handoff.status, "handoff");

    let rev_before_retry = db.inspect_task(task.task_id).unwrap().revision;
    let rev2_id = db
        .decide_review_retry_infra(
            task.task_id,
            rev_before_retry,
            rev1_id,
            "muse-primary",
            "rc-nats-s2b-retry-1",
        )
        .expect("retry_infrastructure appends successor PeerReview");
    assert_ne!(rev2_id, rev1_id);
    let mid_lineage = db.assert_dual_write_parity(task.task_id).unwrap();
    assert_eq!(mid_lineage.head.status, OrchestrationStatus::Blocked);
    assert_eq!(mid_lineage.children.len(), 2);

    consumers.script_review(ReviewDirective::ReportFindings {
        base_revision: base_rev,
        candidate_commit: "a".repeat(40),
        workspace_digest: "5".repeat(64),
        findings: vec![json!({
            "finding_id": "rc-nats-esc-f1",
            "category": "source",
            "summary": "Escalate policy exception to human operator",
            "status": "open"
        })],
    });
    let rev2_done = consumers.step_review().unwrap().unwrap();
    assert_eq!(rev2_done.review_id, rev2_id);

    let rev_before_esc = db.inspect_task(task.task_id).unwrap().revision;
    db.decide_review_escalate(
        task.task_id,
        rev_before_esc,
        rev2_id,
        "muse-primary",
        "rc-nats-s2b-escalate-1",
    )
    .expect("escalate parent CodingTask");

    let final_lineage = db.assert_dual_write_parity(task.task_id).unwrap();
    assert_eq!(final_lineage.head.status, OrchestrationStatus::Escalated);
    assert_eq!(final_lineage.children.len(), 2);
    assert_eq!(final_lineage.verified_artifact_shas.len(), 3);
    assert_eq!(final_lineage.unpruned_kernel_outbox_rows, 0);
}

#[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
fn skip_live_rc_nats_suite_without_features() {
    let smoke = std::env::var("FORGE_RC_SMOKE").unwrap_or_default();
    match smoke.as_str() {
        "" | "0" | "false" => return,
        "1" | "true" => {}
        other => panic!("FORGE_RC_SMOKE must be 0 or 1 (received `{other}`)"),
    }
    let nats = std::env::var("FORGE_RC_NATS_SMOKE").unwrap_or_default();
    match nats.as_str() {
        "" | "0" | "false" => {
            panic!("FORGE_RC_SMOKE=1 in NATS suite requires FORGE_RC_NATS_SMOKE=1");
        }
        "1" | "true" => panic!(
            "FORGE_RC_SMOKE=1 and FORGE_RC_NATS_SMOKE=1 require --features test-doubles,jetstream"
        ),
        other => panic!("FORGE_RC_NATS_SMOKE must be 0 or 1 (received `{other}`)"),
    }
}

#[test]
fn rc_nats_01_outbox_to_nats_to_consumer_double_repair_approve_and_publication_roundtrip() {
    #[cfg(all(feature = "test-doubles", feature = "jetstream"))]
    rc_nats_01_outbox_to_nats_to_consumer_double_repair_approve_and_publication_roundtrip_body();
    #[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
    skip_live_rc_nats_suite_without_features();
}

#[test]
fn rc_nats_02_direct_nats_payload_injection_dedup_inprogress_cancel_and_resolved_ack() {
    #[cfg(all(feature = "test-doubles", feature = "jetstream"))]
    rc_nats_02_direct_nats_payload_injection_dedup_inprogress_cancel_and_resolved_ack_body();
    #[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
    skip_live_rc_nats_suite_without_features();
}

#[test]
fn rc_nats_03_poison_nats_delivery_exhausts_max_deliver_into_db_task_delivery_alerts() {
    #[cfg(all(feature = "test-doubles", feature = "jetstream"))]
    rc_nats_03_poison_nats_delivery_exhausts_max_deliver_into_db_task_delivery_alerts_body();
    #[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
    skip_live_rc_nats_suite_without_features();
}

#[test]
fn rc_nats_04_workspace_merge_wakeup_release_fanout_and_broker_acl_fences() {
    #[cfg(all(feature = "test-doubles", feature = "jetstream"))]
    rc_nats_04_workspace_merge_wakeup_release_fanout_and_broker_acl_fences_body();
    #[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
    skip_live_rc_nats_suite_without_features();
}

#[test]
fn rc_nats_05_dual_outbox_dedup_review_retry_and_escalation_kernel_lineage_roundtrip() {
    #[cfg(all(feature = "test-doubles", feature = "jetstream"))]
    rc_nats_05_dual_outbox_dedup_review_retry_and_escalation_kernel_lineage_roundtrip_body();
    #[cfg(not(all(feature = "test-doubles", feature = "jetstream")))]
    skip_live_rc_nats_suite_without_features();
}
