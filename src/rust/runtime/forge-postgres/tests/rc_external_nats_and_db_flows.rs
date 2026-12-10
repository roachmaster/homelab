//! Release-Candidate external NATS 2.15.3 JetStream + PostgreSQL 16 closed-loop tests
//! driven by `DbTestDriver`, `BrokerHarness`, and `LiveNatsConsumerHarness`.
//!
//! Exercises all four production broker/database loops against real sidecars:
//! 1. DB `OutboxRelay` -> NATS `FORGE_TASKS` -> `LiveNatsConsumerHarness` (`WorkerDelivery` +
//!    `claim_dispatch`) -> review/repair loop -> publication claim.
//! 2. Direct NATS payload injection (`broker.publish_direct`), `Nats-Msg-Id` deduplication,
//!    `+WPI` (`InProgress`) + `-NAK` redelivery, mid-flight cancel, and `Resolved` ACK.
//! 3. Poison message `max_deliver` exhaustion -> NATS `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES`
//!    -> `consume_advisory` -> `forge_agent.task_delivery_alerts` durable dead-letter row.
//! 4. Post-merge DB trigger -> `FORGE_WORKSPACES` (`workspace-codex`, `workspace-grok`) DB
//!    target observation, `FORGE_RELEASES` (`release-portal`, `release-pg-proxy`) fan-out with
//!    `NakOnceThenAck` redelivery, and negative NATS server ACL rejection checks.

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
    db.advertise_worker(&worker_id, incarnation, "grok-primary", &base_rev)
        .expect("advertise grok-primary");
    db.advertise_worker(&worker_id, incarnation, "codex-primary", &base_rev)
        .expect("advertise codex-primary");

    let consumers = LiveNatsConsumerHarness::connect(&db, &broker, worker_id, incarnation)
        .expect("connect LiveNatsConsumerHarness");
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
    assert_eq!(
        db.pump_task_outbox(broker.publisher_adapter(), 16)
            .expect("pump task outbox to live NATS"),
        1
    );
    let snap_published = db.inspect_task(task.task_id).unwrap();
    assert_eq!(snap_published.published_outbox_sequences.len(), 1);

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
        .expect("pulled task 1 from FORGE_TASKS");
    let review1_id = step1.review_id.expect("queued review 1");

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

    assert_eq!(
        db.pump_task_outbox(broker.publisher_adapter(), 16)
            .expect("pump repair wakeup to live NATS"),
        1
    );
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
    assert_eq!(db.inspect_task(task.task_id).unwrap().status, "cancelled");

    broker
        .publish_event(&DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            kind: DeliveryKind::TaskDispatch {
                task_id: task.task_id,
                profile: "codex-primary".into(),
            },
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
    let mut admin =
        forge_postgres::PgSession::connect(db.target().role_config("postgres")).unwrap();
    let event_id: Uuid = admin
        .call_scalar(
            "SELECT event_id FROM forge_agent.coding_events \
             WHERE owner_id = $1 AND task_id = $2 AND sequence = 1",
            &[&db.owner(), &poison_task.task_id],
        )
        .unwrap()
        .unwrap();

    broker
        .publish_event(&DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id,
            kind: DeliveryKind::TaskDispatch {
                task_id: poison_task.task_id,
                profile: "agy-primary".into(),
            },
        })
        .expect("publish dispatch to agy-primary");

    for attempt in 1..=2 {
        consumers.script_task(
            "agy-primary",
            TaskDirective::NakForPoisonExhaustion {
                retry_after: Duration::from_millis(40),
            },
        );
        let step = consumers
            .step_task(&broker, "agy-primary")
            .unwrap()
            .unwrap_or_else(|| panic!("expected poison delivery attempt {attempt}"));
        assert_eq!(step.disposition, TranscriptDisposition::Naked);
        thread::sleep(Duration::from_millis(60));
    }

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
