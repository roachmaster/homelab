//! Offline unit tests for `jetstream` over `ScriptedJetStreamDriver`.

use super::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
use super::*;
use async_nats::jetstream::stream::{DiscardPolicy, RetentionPolicy};

fn base_topology() -> Topology {
    Topology {
        guardian_streams: false,
        task_max_bytes: 1_048_576,
        task_max_deliver: Some(3),
        task_max_age: Duration::from_secs(600),
        release_max_bytes: 1_048_576,
        release_max_age: Duration::from_secs(3600),
        task_pools: vec!["codex-primary".into()],
        retire_empty_task_consumers: Vec::new(),
        release_consumers: vec!["portal".into()],
        workspace_consumers: vec!["ws-proxy".into()],
    }
}

#[test]
fn pull_and_acknowledge_clients_enforce_bounds_ownership_and_errors_offline() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let other_session = JetStreamSession::from_scripted(driver.clone());
    let pull = PullClient(&session);

    // Invalid stream, zero wait, and oversize wait rejected before calling driver
    assert!(pull
        .execute(PullRequest {
            stream: "BAD_STREAM",
            consumer: "c".into(),
            wait: Duration::from_secs(1),
        })
        .is_err());
    assert!(pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "c".into(),
            wait: Duration::ZERO,
        })
        .is_err());
    assert!(pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "c".into(),
            wait: Duration::from_secs(6),
        })
        .is_err());
    assert!(driver.pull_calls().is_empty());

    // Stream lookup error & consumer lookup error propagate
    driver.fail_stream_lookup(RELEASE_STREAM, failed("stream lookup"));
    assert!(pull
        .execute(PullRequest {
            stream: RELEASE_STREAM,
            consumer: "portal".into(),
            wait: Duration::from_secs(1),
        })
        .is_err());
    driver.fail_consumer_lookup(TASK_STREAM, "missing", failed("consumer lookup"));
    assert!(pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "missing".into(),
            wait: Duration::from_secs(1),
        })
        .is_err());

    // Empty queue returns Ok(None); scripted error propagates
    assert!(pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "codex-primary".into(),
            wait: Duration::from_secs(1),
        })
        .unwrap()
        .is_none());
    driver.push_pull(Err(failed("pull")));
    assert!(pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "codex-primary".into(),
            wait: Duration::from_secs(1),
        })
        .is_err());

    // Delivery inspection, progress, retry_after, double_ack, and cross-session rejection
    let mut spec = ScriptedDeliverySpec::simple(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        b"hello-payload".to_vec(),
    );
    spec.delivered = 2;
    driver.push_pull(Ok(Some(spec)));
    let delivery = pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "codex-primary".into(),
            wait: Duration::from_secs(2),
        })
        .unwrap()
        .unwrap();
    assert_eq!(delivery.ack_wait(), Duration::from_secs(30));
    assert_eq!(delivery.delivery_count().unwrap(), 2);
    assert_eq!(delivery.stream_sequence().unwrap(), 1);
    assert_eq!(delivery.payload(), b"hello-payload");
    assert_eq!(delivery.subject(), "forge.tasks.dispatch.codex-primary");

    let ack = AcknowledgeClient {
        session: &session,
        delivery: &delivery,
    };
    ack.progress().unwrap();
    assert!(ack.retry_after(Duration::ZERO).is_err());
    assert!(ack.retry_after(Duration::from_secs(31)).is_err());
    ack.retry_after(Duration::from_secs(4)).unwrap();
    ack.terminate().unwrap();
    ack.execute(()).unwrap();
    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::Progress,
            AckAction::Nak(Some(Duration::from_secs(4))),
            AckAction::Term,
            AckAction::DoubleAck,
        ]
    );

    // Cross-session delivery ownership rejected
    let foreign_ack = AcknowledgeClient {
        session: &other_session,
        delivery: &delivery,
    };
    assert!(foreign_ack.progress().is_err());
    assert!(foreign_ack.execute(()).is_err());

    // Double-ack timeout/error propagated
    let mut fail_spec = ScriptedDeliverySpec::simple(TASK_STREAM, "codex-primary", "s", b"x");
    fail_spec.double_ack_error = Some(failed("acknowledgment timeout"));
    driver.push_pull(Ok(Some(fail_spec)));
    let d2 = pull
        .execute(PullRequest {
            stream: TASK_STREAM,
            consumer: "codex-primary".into(),
            wait: Duration::from_secs(1),
        })
        .unwrap()
        .unwrap();
    assert!(AcknowledgeClient {
        session: &session,
        delivery: &d2,
    }
    .execute(())
    .is_err());
}

#[test]
fn original_dispatch_id_publish_and_readiness_checks_work_offline() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let pull = PullClient(&session);

    // check_connection & check_streams
    session.check_connection().unwrap();
    driver.set_connection_error(Some(failed("connection check timeout")));
    assert!(session.check_connection().is_err());
    driver.set_connection_error(None);
    assert!(session.check_streams().is_err());

    driver.seed_stream(
        stream::Config {
            name: TASK_STREAM.into(),
            ..stream_defaults()
        },
        1,
    );
    driver.seed_stream(
        stream::Config {
            name: RELEASE_STREAM.into(),
            ..stream_defaults()
        },
        1,
    );
    session.check_streams().unwrap();

    // PublishRequest + error propagation
    let receipt = session
        .execute(PublishRequest {
            stream: TASK_STREAM.into(),
            subject: "forge.tasks.dispatch.codex".into(),
            message_id: "msg-1".into(),
            payload: b"body".to_vec(),
        })
        .unwrap();
    assert_eq!(receipt.stream, TASK_STREAM);
    assert_eq!(receipt.sequence, 1);
    assert_eq!(driver.published().len(), 1);
    driver.set_publish_error(Some(failed("publication")));
    assert!(session
        .execute(PublishRequest {
            stream: TASK_STREAM.into(),
            subject: "s".into(),
            message_id: "m".into(),
            payload: Vec::new(),
        })
        .is_err());

    // original_dispatch_id cases
    let mut bad_route = ScriptedDeliverySpec::simple(TASK_STREAM, "wrong", "sub", b"{}");
    bad_route.published_nanos = 500;
    let mut adv_spec =
        ScriptedDeliverySpec::simple(ADVISORY_STREAM, ADVISORY_CONSUMER, "adv", b"{}");
    adv_spec.published_nanos = 500;
    driver.push_pull(Ok(Some(bad_route)));
    driver.push_pull(Ok(Some(adv_spec)));
    let wrong_deliv = pull
        .execute(PullRequest {
            stream: ADVISORY_STREAM,
            consumer: ADVISORY_CONSUMER.into(),
            wait: Duration::from_secs(1),
        })
        .unwrap()
        .unwrap();
    assert!(session
        .original_dispatch_id(&wrong_deliv, "codex", 10)
        .is_err());

    let adv = pull
        .execute(PullRequest {
            stream: ADVISORY_STREAM,
            consumer: ADVISORY_CONSUMER.into(),
            wait: Duration::from_secs(1),
        })
        .unwrap()
        .unwrap();
    assert!(session.original_dispatch_id(&adv, "codex", 0).is_err());
    assert_eq!(
        session.original_dispatch_id(&adv, "codex", 99).unwrap(),
        None
    );

    driver.seed_raw_message(
        TASK_STREAM,
        7,
        400,
        "forge.tasks.dispatch.codex",
        Some("id-7"),
    );
    driver.seed_raw_message(
        TASK_STREAM,
        8,
        900,
        "forge.tasks.dispatch.codex",
        Some("too-late"),
    );
    assert_eq!(
        session
            .original_dispatch_id(&adv, "codex", 7)
            .unwrap()
            .as_deref(),
        Some("id-7")
    );
    assert_eq!(
        session.original_dispatch_id(&adv, "other", 7).unwrap(),
        None
    );
    assert_eq!(
        session.original_dispatch_id(&adv, "codex", 8).unwrap(),
        None
    );

    driver.fail_raw_lookup(Some(failed("original task lookup")));
    assert!(session.original_dispatch_id(&adv, "codex", 7).is_err());
}

#[test]
fn topology_configuration_migration_drift_and_retirement_run_offline() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());

    // Invalid max_deliver / zero retention rejected
    let mut bad = base_topology();
    bad.task_max_deliver = Some(1);
    assert!(session.configure_topology(bad).is_err());
    let mut zero_age = base_topology();
    zero_age.task_max_age = Duration::ZERO;
    assert!(session.configure_topology(zero_age).is_err());

    // Fresh full provision succeeds and reports consumer counts
    let mut topo = base_topology();
    topo.retire_empty_task_consumers = vec!["legacy-empty".into()];
    driver.seed_consumer(
        TASK_STREAM,
        "legacy-empty",
        "forge.tasks.dispatch.legacy-empty",
        3,
        0,
    );
    let report = session.configure_topology(topo.clone()).unwrap();
    assert_eq!(
        report,
        ConfigureReport {
            task_consumers: 1,
            release_consumers: 1,
            workspace_consumers: 1,
        }
    );
    assert!(!driver.has_consumer(TASK_STREAM, "legacy-empty"));

    // Non-empty consumer retirement rejected
    driver.seed_consumer(
        TASK_STREAM,
        "busy-old",
        "forge.tasks.dispatch.busy-old",
        3,
        2,
    );
    let mut retire_busy = topo.clone();
    retire_busy.retire_empty_task_consumers = vec!["busy-old".into()];
    assert!(session
        .configure_topology(retire_busy)
        .unwrap_err()
        .to_string()
        .contains("not empty"));

    // Explicit one-time TASK_STREAM retention migration & consumer max_deliver migration
    let mig_driver = ScriptedJetStreamDriver::new();
    let mig_sess = JetStreamSession::from_scripted(mig_driver.clone());
    mig_driver.seed_stream(
        stream::Config {
            name: TASK_STREAM.into(),
            subjects: vec!["forge.tasks.dispatch.>".into()],
            retention: RetentionPolicy::WorkQueue,
            discard: DiscardPolicy::New,
            max_bytes: 1_048_576,
            max_age: Duration::ZERO,
            ..stream_defaults()
        },
        42,
    );
    mig_driver.seed_consumer(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        -1,
        0,
    );
    assert!(mig_sess.configure_topology(base_topology()).is_ok());

    // Stream config drift rejected
    let drift_driver = ScriptedJetStreamDriver::new();
    let drift_sess = JetStreamSession::from_scripted(drift_driver.clone());
    drift_driver.seed_stream(
        stream::Config {
            name: TASK_STREAM.into(),
            subjects: vec!["forge.tasks.wrong.>".into()],
            ..stream_defaults()
        },
        1,
    );
    assert!(drift_sess.configure_topology(base_topology()).is_err());

    // Consumer drift rejected
    let cdrift_driver = ScriptedJetStreamDriver::new();
    let cdrift_sess = JetStreamSession::from_scripted(cdrift_driver.clone());
    cdrift_driver.seed_consumer(TASK_STREAM, "codex-primary", "wrong.subject", 3, 0);
    assert!(cdrift_sess.configure_topology(base_topology()).is_err());

    // JetStreamError Display formatting
    let err = failed("sample");
    assert_eq!(format!("{err}"), "JetStream sample failed");
}

#[test]
fn workspace_publish_routes_preserve_live_streams_and_install_scoped_consumers() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let topology = Topology {
        guardian_streams: true,
        workspace_consumers: vec!["codex".into(), "grok".into()],
        ..base_topology()
    };
    session.configure_topology(topology.clone()).unwrap();
    let mut workspaces = driver.get_stream_info(WORKSPACE_STREAM).unwrap().config;
    workspaces.subjects = vec![WORKSPACE_SUBJECT.into()];
    driver.seed_stream(workspaces, 123);
    let mut guardians = driver.get_stream_info(GUARDIAN_STREAM).unwrap().config;
    guardians.subjects = GUARDIAN_SUBJECTS.map(str::to_owned).to_vec();
    guardians.sources = None;
    driver.seed_stream(guardians, 456);

    session.configure_topology(topology.clone()).unwrap();
    session.configure_topology(topology).unwrap();

    let workspaces = driver.get_stream_info(WORKSPACE_STREAM).unwrap();
    assert_eq!(workspaces.created_nanos, 123);
    assert_eq!(
        workspaces.config.subjects,
        [WORKSPACE_SUBJECT, WORKSPACE_PVC_READY_FILTER, WORKSPACE_PR_READY_FILTER]
    );
    let guardians = driver.get_stream_info(GUARDIAN_STREAM).unwrap();
    assert_eq!(guardians.created_nanos, 456);
    let sources = guardians.config.sources.unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].name, WORKSPACE_STREAM);
    assert_eq!(sources[0].subject_transforms, [
        stream::SubjectTransform {
            source: "forge.workspaces.pr-ready.codex".into(),
            destination: "forge.guardian.main.pr-ready.codex".into(),
        },
        stream::SubjectTransform {
            source: "forge.workspaces.pr-ready.grok".into(),
            destination: "forge.guardian.main.pr-ready.grok".into(),
        },
    ]);
    for agent in ["codex", "grok"] {
        let name = format!("pvc-ready-{agent}");
        let durable = driver.consumer_info(WORKSPACE_STREAM, &name).unwrap();
        assert_eq!(durable.config.filter_subject, format!("forge.workspaces.pvc-ready.{agent}"));
    }
    let main = driver.consumer_info(GUARDIAN_STREAM, "main").unwrap();
    assert_eq!(main.config.filter_subject, "forge.guardian.main.*");
    let publish = driver.consumer_info(GUARDIAN_STREAM, GUARDIAN_PR_READY_CONSUMER).unwrap();
    assert_eq!(publish.config.filter_subject, "forge.guardian.main.pr-ready.*");
}

#[test]
fn guardian_streams_without_workspaces_use_declared_subjects_and_bounded_file_storage() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let topology = Topology {
        guardian_streams: true,
        workspace_consumers: Vec::new(),
        ..base_topology()
    };
    session.configure_topology(topology.clone()).unwrap();

    for (name, subjects) in [
        (
            GUARDIAN_STREAM,
            vec![
                "forge.guardian.main.*",
                "forge.guardian.rc.*",
                "forge.guardian.release.*",
            ],
        ),
        (
            DEFECT_STREAM,
            vec![
                "forge.defects.main.*",
                "forge.defects.rc.*",
                "forge.defects.release.*",
            ],
        ),
    ] {
        let config = driver.get_stream_info(name).unwrap().config;
        assert_eq!(config.subjects, subjects);
        assert_eq!(config.retention, RetentionPolicy::Limits);
        assert_eq!(config.storage, StorageType::File);
        assert_eq!(config.max_bytes, topology.release_max_bytes);
        assert_eq!(config.max_age, topology.release_max_age);
    }
}

#[test]
fn orchestrator_consumer_max_deliver_and_subject_listing_work_offline() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());

    // Fresh configure_topology bounds FORGE_ORCHESTRATOR / forge-release-orchestrator.
    session.configure_topology(base_topology()).unwrap();
    assert_eq!(
        driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );

    // Migrating an existing unbounded (-1) orchestrator consumer upgrades in place.
    let mig_driver = ScriptedJetStreamDriver::new();
    let mig_session = JetStreamSession::from_scripted(mig_driver.clone());
    mig_driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        ORCHESTRATOR_SUBJECT,
        -1,
        1,
    );
    mig_session.configure_topology(base_topology()).unwrap();
    assert_eq!(
        mig_driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );

    // ensure_consumer_max_deliver upgrades -1 in place, respects stricter broker bound,
    // rejects invalid bounds, and surfaces update failures.
    let boot_driver = ScriptedJetStreamDriver::new();
    let boot_session = JetStreamSession::from_scripted(boot_driver.clone());
    boot_driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        ORCHESTRATOR_SUBJECT,
        -1,
        0,
    );
    assert!(boot_session
        .ensure_consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER, 1)
        .is_err());
    assert_eq!(
        boot_session
            .ensure_consumer_max_deliver(
                ORCHESTRATOR_STREAM,
                ORCHESTRATOR_CONSUMER,
                ORCHESTRATOR_MAX_DELIVER,
            )
            .unwrap(),
        ORCHESTRATOR_MAX_DELIVER
    );
    assert_eq!(
        boot_driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );
    // Broker has 5, local asks for 10 -> effective ceiling is 5.
    assert_eq!(
        boot_session
            .ensure_consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER, 10)
            .unwrap(),
        ORCHESTRATOR_MAX_DELIVER
    );
    // Broker has -1 and update is denied -> error propagated.
    boot_driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        ORCHESTRATOR_SUBJECT,
        -1,
        0,
    );
    boot_driver.set_update_consumer_error(Some(failed("permission denied")));
    assert!(boot_session
        .ensure_consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER, 5)
        .is_err());

    // list_subject_messages filters by stream and subject in sequence order.
    session
        .execute(PublishRequest {
            stream: DEFECT_STREAM.into(),
            subject: "forge.defects.release.pg-proxy".into(),
            message_id: "m1".into(),
            payload: b"rollback".to_vec(),
        })
        .unwrap();
    session
        .execute(PublishRequest {
            stream: DEFECT_STREAM.into(),
            subject: "forge.defects.release.dlq".into(),
            message_id: "m2".into(),
            payload: b"poison-1".to_vec(),
        })
        .unwrap();
    session
        .execute(PublishRequest {
            stream: DEFECT_STREAM.into(),
            subject: "forge.defects.release.dlq".into(),
            message_id: "m3".into(),
            payload: b"poison-2".to_vec(),
        })
        .unwrap();
    let listed = session
        .list_subject_messages(DEFECT_STREAM, "forge.defects.release.dlq", 10)
        .unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].sequence, 2);
    assert_eq!(listed[0].payload, b"poison-1");
    assert_eq!(listed[1].sequence, 3);
    assert_eq!(listed[1].payload, b"poison-2");
    assert!(session
        .list_subject_messages(DEFECT_STREAM, "forge.defects.release.dlq", 0)
        .is_err());
}

#[test]
fn configure_confirms_and_adopts_live_shaped_consumers_and_verifies_updates() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());

    // Live-shaped FORGE_TASKS consumers: one already bounded (max_deliver=5),
    // one unlimited via omitted JSON default (max_deliver=0) with filter_subjects list.
    driver.seed_live_consumer(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        false,
        5,
        0,
    );
    driver.seed_live_consumer(
        TASK_STREAM,
        "agy-primary",
        "forge.tasks.dispatch.agy-primary",
        true,
        0,
        0,
    );
    // Live-shaped FORGE_ORCHESTRATOR consumer starting at 0 upgrades to 5 with read-back confirm.
    driver.seed_live_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        ORCHESTRATOR_SUBJECT,
        false,
        0,
        0,
    );
    driver.set_update_consumer_stale_response(true);

    let topo = Topology {
        task_max_deliver: None,
        task_pools: vec!["codex-primary".into(), "agy-primary".into()],
        ..base_topology()
    };
    session.configure_topology(topo.clone()).unwrap();
    assert_eq!(
        driver.consumer_max_deliver(TASK_STREAM, "codex-primary"),
        Some(5)
    );
    assert_eq!(
        driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );
    // Idempotent re-run succeeds with no drift.
    session.configure_topology(topo).unwrap();
}
