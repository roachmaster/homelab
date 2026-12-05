//! Renewal, checkpoint and settlement share the exact same fenced lease triple.
use super::lease;
use serde_json::json;
use uuid::Uuid;

#[test]
fn parse_retains_both_uuids_and_refuses_counters_outside_the_ledger_type() {
    let operation = Uuid::new_v4();
    let token = Uuid::new_v4();
    let mut job = json!({"operation_id":operation,"lease_token":token});
    for valid in [1, i32::MAX] {
        job["generation"] = json!(valid);
        assert_eq!(lease(&job).unwrap(), (operation, valid, token));
    }
    for invalid in [
        json!(0),
        json!(-1),
        json!(4294967297_i64),
        json!(i64::MIN),
        json!(1.5),
        json!("1"),
        serde_json::Value::Null,
    ] {
        job["generation"] = invalid;
        assert!(lease(&job)
            .unwrap_err()
            .to_string()
            .contains("Invalid repair lease generation"));
    }
}
