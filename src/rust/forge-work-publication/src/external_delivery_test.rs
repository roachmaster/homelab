use super::*;
use serde_json::json;

#[test]
fn lease_document_shape() {
    let value = json!({
        "action_id": "a",
        "workflow_id": "w",
        "project_alias": "homelab",
        "kind": "publish",
        "generation": 3,
        "token": "t",
        "lease_until": "2026-11-27T00:00:00Z",
        "request": {"x": 1},
    });
    let lease = ExternalDeliveryLease::from_value(&value).unwrap();
    assert_eq!(lease.generation, 3);
    let mut extra = value.clone();
    extra["surprise"] = json!(1);
    assert!(ExternalDeliveryLease::from_value(&extra).is_none());
}
