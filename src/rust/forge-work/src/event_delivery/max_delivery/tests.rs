//! Verify identity, durable-write ordering and lost-response recovery.
use super::*;
use serde_json::json;
use std::cell::RefCell;

const ROUTE: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.grok";
fn payload() -> serde_json::Value {
    json!({"type":"io.nats.jetstream.advisory.v1.max_deliver","id":"unique","stream":"FORGE_TASKS","consumer":"grok","stream_seq":42,"deliveries":7})
}

#[test]
fn malformed_identity_never_starts_a_lookup_or_records_a_diagnostic() {
    for (key, wrong) in [
        ("type", json!("other")),
        ("id", json!("")),
        ("consumer", json!("codex")),
        ("stream", json!("OTHER")),
        ("stream_seq", json!(0)),
        ("deliveries", json!(-1)),
    ] {
        let mut value = payload();
        value[key] = wrong;
        assert!(MaxDelivery::decode(ROUTE, &serde_json::to_vec(&value).unwrap()).is_err());
    }
    assert!(MaxDelivery::decode(
        "forge.tasks.dispatch.grok",
        &serde_json::to_vec(&payload()).unwrap()
    )
    .is_err());
}

#[test]
fn durable_diagnostic_precedes_ack_and_store_failure_leaves_delivery_outstanding() {
    struct Store<'a>(&'a RefCell<Vec<String>>, bool);
    impl IoClient for Store<'_> {
        type Request = DeliveryDiagnostic;
        type Response = ();
        type Error = DeliveryError;
        fn execute(&self, request: DeliveryDiagnostic) -> Result<(), DeliveryError> {
            assert_eq!(request.advisory.sequence, 42);
            assert_eq!(request.event, Some(Uuid::from_u128(7)));
            self.0.borrow_mut().push("persist".into());
            if self.1 {
                Err(DeliveryError::Store("offline".into()))
            } else {
                Ok(())
            }
        }
    }
    for offline in [true, false] {
        let calls = RefCell::new(Vec::new());
        let result = record_before_ack(
            ROUTE,
            &serde_json::to_vec(&payload()).unwrap(),
            |a| {
                assert_eq!(a.pool, "grok");
                calls.borrow_mut().push("read".into());
                Ok(Some(Uuid::from_u128(7).to_string()))
            },
            &Store(&calls, offline),
            || {
                calls.borrow_mut().push("ack".into());
                Ok(())
            },
        );
        assert_eq!(result.is_err(), offline);
        let expected = if offline {
            vec!["read", "persist"]
        } else {
            vec!["read", "persist", "ack"]
        };
        assert_eq!(*calls.borrow(), expected);
    }
}
