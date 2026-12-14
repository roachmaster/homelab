use super::super::*;
use std::cell::Cell;
pub(super) fn hint(project: &str) -> Vec<u8> {
    serde_json::to_vec(
        &serde_json::json!({"schema_version":1,"kind":"workspace_wake",
            "event_id":"ee9990ba-a143-4807-9fa3-c8c0302bc601","project":project}),
    )
    .unwrap()
}
#[test]
fn durable_turn_governs_acknowledgment_and_scope() {
    let calls = Cell::new(0);
    let accept = || {
        calls.set(calls.get() + 1);
        true
    };
    assert!(
        !acknowledge_after_turn(WORKSPACE_SUBJECT, &hint("homelab"), "homelab", || false).unwrap()
    );
    assert!(
        acknowledge_after_turn(WORKSPACE_SUBJECT, &hint("homelab"), "homelab", accept).unwrap()
    );
    assert!(
        acknowledge_after_turn(WORKSPACE_SUBJECT, &hint("another"), "homelab", accept).unwrap()
    );
    assert!(
        acknowledge_after_turn("forge.tasks.dispatch", &hint("homelab"), "homelab", accept)
            .is_err()
    );
    assert!(acknowledge_after_turn(WORKSPACE_SUBJECT, b"{}", "homelab", accept).is_err());
    assert_eq!(calls.get(), 1);
}

#[test]
fn broker_redelivery_reaches_the_installed_coordinator_and_settles_after_job_admission() {
    use crate::workspace_wake::CoordinatorHealth;
    use forge_postgres::{
        boot::installed_workspace_proxy_with,
        io_client::workspace_fixture::{assignment, WorkspaceDatabase},
    };
    use forge_work::worker::workspace_sync::Target;
    use std::{os::unix::net::UnixListener, sync::Arc, thread};

    use std::os::unix::fs::DirBuilderExt;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("forge-wake-{}-{nonce}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let socket = dir.join("turn.sock");
    let body = hint("homelab");
    let db = Arc::new(WorkspaceDatabase::default());
    db.desire(Target {
        sequence: 9,
        revision: "c".repeat(40),
    });
    // Before the coordinator is listening the message remains eligible for redelivery.
    deliver(WORKSPACE_SUBJECT, &body, &socket, |delay| {
        assert_eq!(delay, Some(Duration::from_secs(5)));
        assert!(db.orders().is_empty());
        Ok(())
    })
    .unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let assignment = assignment();
    let holder = assignment.coordinator_id().unwrap();
    let proxy = installed_workspace_proxy_with(assignment.clone(), holder, db.clone()).unwrap();
    thread::scope(|threads| {
        let server = threads.spawn(move || {
            let mut health = CoordinatorHealth::default();
            for _ in 0..2 {
                health.handle(listener.accept().unwrap().0, &proxy).unwrap();
            }
        });
        let mut lease = None;
        for replay in [false, true] {
            let receipt = deliver(WORKSPACE_SUBJECT, &body, &socket, |delay| {
                assert_eq!(delay, None);
                let orders = db.orders();
                assert_eq!(orders.len(), 1);
                let (id, intent) = orders.first_key_value().unwrap();
                assert_eq!(intent["assignment"], serde_json::json!(assignment));
                assert_eq!(intent["main"], "c".repeat(40));
                assert_eq!(intent["lease"], id.to_string());
                if replay {
                    assert_eq!(lease, Some(*id));
                    Ok(())
                } else {
                    lease = Some(*id);
                    Err("lost broker acknowledgment".into())
                }
            });
            assert_eq!(receipt.is_ok(), replay);
        }
        server.join().unwrap();
    });
    std::fs::remove_file(socket).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn q17_slice4_scripted_jetstream_observe_and_observe_pvc_cover_all_settlement_paths() {
    use forge_clients::jetstream::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
    use forge_postgres::io_client::workspace_fixture::assignment;
    use std::sync::mpsc;

    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let mut assign = assignment();
    assign.claim = format!("forge-{}-proxy-smoke-workspace", assign.scope.agent);
    let agent = assign.scope.agent.clone();

    // 1. Empty pulls return Ok(()) with zero acks
    observe(&session, &agent).unwrap();
    observe_pvc(&session, &assign, &|_| Ok(true)).unwrap();
    assert!(driver.ack_actions().is_empty());

    // 2. observe(): unrelated project wake -> ACK; matching project wake with no socket -> NAK(5s); invalid subject -> NAK(30s) + Err
    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &agent,
        WORKSPACE_SUBJECT,
        hint("other-project"),
    ))));
    observe(&session, &agent).unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &agent,
        WORKSPACE_SUBJECT,
        hint("homelab"),
    ))));
    observe(&session, &agent).unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &agent,
        "forge.wrong.subject",
        hint("homelab"),
    ))));
    assert!(observe(&session, &agent).is_err());

    // 3. observe_pvc(): Ok(true) -> ACK, Ok(false) -> NAK(5s), Err -> NAK(30s), invalid payload -> NAK(30s)
    let pvc_subject = workspace_pvc_ready_subject(&agent);
    let pvc_consumer = workspace_pvc_ready_consumer(&agent);
    let pvc_event = DeliveryEvent {
        schema_version: forge_work::event_delivery::DELIVERY_SCHEMA_VERSION,
        event_id: "ee9990ba-a143-4807-9fa3-c8c0302bc602".parse().unwrap(),
        kind: DeliveryKind::WorkspacePvcReady(WorkspacePvcReady {
            owner: assign.scope.owner.clone(),
            project: assign.scope.project.clone(),
            agent: assign.scope.agent.clone(),
            namespace: assign.namespace.clone(),
            claim: assign.claim.clone(),
            branch: assign.branch.clone(),
            lease: "ee9990ba-a143-4807-9fa3-c8c0302bc603".parse().unwrap(),
            head_sha: "d".repeat(40),
        }),
    };
    let pvc_bytes = pvc_event.to_payload().unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &pvc_consumer,
        &pvc_subject,
        pvc_bytes.clone(),
    ))));
    observe_pvc(&session, &assign, &|ready| {
        assert_eq!(ready.head_sha, "d".repeat(40));
        Ok(true)
    })
    .unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &pvc_consumer,
        &pvc_subject,
        pvc_bytes.clone(),
    ))));
    observe_pvc(&session, &assign, &|_| Ok(false)).unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &pvc_consumer,
        &pvc_subject,
        pvc_bytes,
    ))));
    observe_pvc(&session, &assign, &|_| Err("not ready".into())).unwrap();

    driver.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        WORKSPACE_STREAM,
        &pvc_consumer,
        &pvc_subject,
        b"not-json".to_vec(),
    ))));
    observe_pvc(&session, &assign, &|_| Ok(true)).unwrap();

    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::DoubleAck,
            AckAction::Nak(Some(Duration::from_secs(5))),
            AckAction::Nak(Some(Duration::from_secs(30))),
            AckAction::DoubleAck,
            AckAction::Nak(Some(Duration::from_secs(5))),
            AckAction::Nak(Some(Duration::from_secs(30))),
            AckAction::Nak(Some(Duration::from_secs(30))),
        ]
    );

    // 4. connect() fails closed without /run/forge-workspace-nats, and listen() exits cleanly on stop signal
    assert!(connect(&agent).is_err());
    let (tx, rx) = mpsc::channel();
    let assign_clone = assign.clone();
    let handle = std::thread::spawn(move || {
        listen(&assign_clone, rx, |_| Ok(true));
    });
    std::thread::sleep(Duration::from_millis(100));
    tx.send(()).unwrap();
    handle.join().unwrap();
}
