//! Covers bounded notification ingestion and caller-scoped replay without LISTEN.

use super::*;

const CHANNEL: &str = "forge_agent_jobs";

fn subscriber(name: &str) -> Caller {
    Caller {
        name: name.into(),
        owner: "fixture-owner".into(),
        actor: name.into(),
        role: "fixture-role".into(),
        allowed: BTreeMap::from([("subscribe".into(), [CHANNEL.into()].into())]),
    }
}

fn ready_hub() -> Notifications {
    let hub = Notifications::new();
    hub.shared
        .state
        .lock()
        .unwrap()
        .channels
        .get_mut(CHANNEL)
        .unwrap()
        .ready = true;
    hub
}

#[test]
fn notifications_replay_once_per_subscriber_and_preserve_payload_identity() {
    let hub = ready_hub();
    let first = subscriber("first");
    let second = subscriber("second");
    assert_eq!(
        hub.wait(&first, CHANNEL, 0.0),
        Ok(json!({"notifications":[]}))
    );
    record_notification(&hub.shared, CHANNEL, CHANNEL, "one", 42);
    record_notification(&hub.shared, CHANNEL, "different", "ignore", 7);
    record_notification(&hub.shared, CHANNEL, CHANNEL, &"x".repeat(8193), 8);
    let one = json!({"channel":CHANNEL,"payload":"one","pid":42});
    assert_eq!(
        hub.wait(&first, CHANNEL, 0.0),
        Ok(json!({"notifications":[one]}))
    );
    record_notification(&hub.shared, CHANNEL, CHANNEL, "two", 43);
    let two = json!({"channel":CHANNEL,"payload":"two","pid":43});
    assert_eq!(
        hub.wait(&first, CHANNEL, 0.0),
        Ok(json!({"notifications":[two]}))
    );
    assert_eq!(
        hub.wait(&second, CHANNEL, 0.0),
        Ok(json!({"notifications":[one,two]}))
    );
    assert_eq!(
        hub.wait(&second, CHANNEL, 0.0),
        Ok(json!({"notifications":[]}))
    );
}

#[test]
fn notifications_keep_the_last_thousand_and_signal_terminal_shutdown() {
    let mut hub = ready_hub();
    let caller = subscriber("fixture");
    for sequence in 0..=1000 {
        record_notification(&hub.shared, CHANNEL, CHANNEL, &sequence.to_string(), 42);
    }
    let response = hub.wait(&caller, CHANNEL, 0.0).unwrap();
    let retained = response["notifications"].as_array().unwrap();
    assert_eq!(retained.len(), 1000);
    assert_eq!(retained[0]["payload"], "1");
    assert_eq!(retained[999]["payload"], "1000");
    hub.stop_waiters();
    assert_eq!(hub.wait(&caller, CHANNEL, 0.0), Err(ProxyError::Closed));
    hub.shutdown();
    assert_eq!(hub.wait(&caller, CHANNEL, 0.0), Err(ProxyError::Closed));
}

#[test]
fn notifications_distinguish_timeout_validation_permission_and_disconnection() {
    let hub = Notifications::new();
    let mut caller = subscriber("fixture");
    for invalid in [f64::NAN, f64::INFINITY, -1.0, 30.0001] {
        assert_eq!(
            hub.wait(&caller, CHANNEL, invalid),
            Err(ProxyError::Invalid)
        );
    }
    assert_eq!(
        hub.wait(&caller, "foreign-channel", 0.0),
        Err(ProxyError::Forbidden)
    );
    assert_eq!(hub.wait(&caller, CHANNEL, 0.0), Err(ProxyError::Database));
    let allowed = caller.allowed.get_mut("subscribe").unwrap();
    allowed.clear();
    assert_eq!(hub.wait(&caller, CHANNEL, 0.0), Err(ProxyError::Forbidden));
}
