//! Recovery lease validation and reconciliation row decoding.

use super::*;
use serde_json::json;

fn entry() -> Value {
    json!({
        "owner_id": "roachmaster",
        "task_id": "11111111-1111-1111-1111-111111111111",
        "project_alias": "homelab",
        "base_revision": "a3ec03b",
        "attempt_id": "22222222-2222-2222-2222-222222222222",
        "worker_id": "worker-1",
        "incarnation": "33333333-3333-3333-3333-333333333333",
        "unit_name": "forge-coding-worker"
    })
}

#[test]
fn recovery_lease_decodes() {
    let lease = RecoveryLease::from_json(&entry()).unwrap();
    assert_eq!(lease.owner_id, "roachmaster");
    assert_eq!(
        lease.attempt_id.to_string(),
        "22222222-2222-2222-2222-222222222222"
    );
}

#[test]
fn recovery_lease_missing_field_is_protocol() {
    let mut bad = entry();
    bad.as_object_mut().unwrap().remove("unit_name");
    assert!(matches!(
        RecoveryLease::from_json(&bad),
        Err(AdapterError::Protocol(_))
    ));
}
