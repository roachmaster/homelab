//! Workflow SQL value binding and row identifier validation.

use super::*;
use serde_json::json;

#[test]
fn column_types_follow_the_python_row_shapes() {
    // owner_id and worker_id are names, not uuids, despite the
    // _id suffix.
    assert_eq!(
        col_type("coding_tasks", "owner_id", &json!("lrocha")),
        Ty::Text
    );
    assert_eq!(
        col_type("coding_workflow_actions", "worker_id", &json!("w")),
        Ty::Text
    );
    assert_eq!(
        col_type("coding_tasks", "workflow_id", &json!("x")),
        Ty::Uuid
    );
    assert_eq!(col_type("coding_tasks", "id", &json!("x")), Ty::Uuid);
    assert_eq!(col_type("coding_tasks", "created_at", &json!("x")), Ty::Ts);
    assert_eq!(col_type("coding_tasks", "revision", &json!(3)), Ty::Int);
    assert_eq!(
        col_type("coding_workflows", "plan_revisions", &json!(1)),
        Ty::Int4
    );
    assert_eq!(
        col_type("coding_workflow_reviews", "review_generation", &json!(0)),
        Ty::Int4
    );
    for column in [
        "review_no",
        "round",
        "stagnant_rounds",
        "infrastructure_retries",
    ] {
        assert_eq!(
            col_type("coding_reviews", column, &json!(0)),
            Ty::Int4,
            "coding_reviews.{column}"
        );
    }
    assert_eq!(
        col_type("coding_workflows", "plan_revisions", &Value::Null),
        Ty::Int4
    );
    assert_eq!(col_type("coding_tasks", "enabled", &json!(true)), Ty::Bool);
    assert_eq!(col_type("coding_tasks", "snapshot", &json!({})), Ty::Json);
    assert_eq!(col_type("coding_tasks", "title", &json!("t")), Ty::Text);
    // A null falls back to the name rules.
    assert_eq!(
        col_type("coding_tasks", "plan_decision_id", &Value::Null),
        Ty::Uuid
    );
    assert_eq!(
        col_type("coding_tasks", "cancelled_at", &Value::Null),
        Ty::Ts
    );
}

#[test]
fn placeholders_carry_the_casts() {
    assert_eq!(placeholder(2, Ty::Ts), "$2::text::timestamptz");
    assert_eq!(placeholder(4, Ty::Int), "$4::bigint");
    assert_eq!(placeholder(5, Ty::Int4), "$5::integer");
    assert_eq!(placeholder(3, Ty::Json), "$3::jsonb");
    assert_eq!(placeholder(1, Ty::Uuid), "$1::uuid");
    assert_eq!(placeholder(4, Ty::Text), "$4");
}

#[test]
fn bind_int4_enforces_i32_bounds_and_preserves_bigint() {
    let mut params: Params = Vec::new();
    bind(&mut params, Ty::Int4, &json!(2)).unwrap();
    bind(&mut params, Ty::Int4, &Value::Null).unwrap();
    bind(&mut params, Ty::Int, &json!(i64::MAX)).unwrap();
    assert_eq!(params.len(), 3);

    let mut overflow: Params = Vec::new();
    assert!(bind(&mut overflow, Ty::Int4, &json!(i64::MAX)).is_err());
}

#[test]
fn uuid_of_is_lenient() {
    let id = Uuid::new_v4();
    assert_eq!(uuid_of(&json!(id.to_string())), id);
    assert_eq!(uuid_of(&json!("nope")), Uuid::default());
    assert_eq!(uuid_of(&Value::Null), Uuid::default());
}
