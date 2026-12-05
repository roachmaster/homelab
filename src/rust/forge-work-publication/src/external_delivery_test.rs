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
    let mut counter = value.clone();
    for valid in [1, i32::MAX] {
        counter["generation"] = json!(valid);
        assert_eq!(
            ExternalDeliveryLease::from_value(&counter)
                .unwrap()
                .generation,
            i64::from(valid)
        );
    }
    for invalid in [
        json!(0),
        json!(-1),
        json!(4_294_967_297_i64),
        json!("1"),
        json!(1.1),
    ] {
        counter["generation"] = invalid;
        assert!(ExternalDeliveryLease::from_value(&counter).is_none());
    }
    let mut extra = value.clone();
    extra["surprise"] = json!(1);
    assert!(ExternalDeliveryLease::from_value(&extra).is_none());
}
