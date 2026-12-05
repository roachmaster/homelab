use super::*;
use std::cell::Cell;
fn hint(project: &str) -> Vec<u8> {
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
    use forge_work_worker::workspace_sync::Target;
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

#[path = "workspace_delivery_sagas.rs"]
mod sagas;
