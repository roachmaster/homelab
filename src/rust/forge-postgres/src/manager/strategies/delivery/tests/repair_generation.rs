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

#[test]
fn pg_delivery_repair_store_claim_renew_checkpoint_finish_work_offline() {
    use super::PgDeliveryRepairStore;
    use crate::boot::memory::{test_pg_config, FixtureRow, ScriptedReply, ScriptedSessionProvider};
    use forge_work::publication::delivery_repair::DeliveryRepairStorePort;

    let sessions = ScriptedSessionProvider::new();
    let mut store =
        PgDeliveryRepairStore::from_session(sessions.database_session(&test_pg_config("codex")));
    let job = json!({
        "operation_id": Uuid::new_v4().to_string(),
        "generation": 1,
        "lease_token": Uuid::new_v4().to_string(),
    });
    sessions.on_sql(
        "delivery_repair_claim",
        ScriptedReply::json_col(job.clone()),
    );
    assert_eq!(store.claim("w1").unwrap(), Some(job.clone()));

    sessions.on_sql(
        "delivery_repair_",
        ScriptedReply::single_row(FixtureRow::new().bool("ok", true)),
    );
    assert!(store.renew(&job).unwrap());
    assert!(store.checkpoint(&job, &json!({"step": 1})).unwrap());
    assert!(store
        .finish(&job, "completed", &json!({}), &"x".repeat(3000))
        .unwrap());
}
