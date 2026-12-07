//! External workflow bindings and valid SQL parameter shapes.

use super::*;
use serde_json::json;
use serde_json::Value;

#[test]
fn external_column_types_and_placeholders_handle_int4_and_bigint() {
    for (table, column, value) in [
        (
            "forge_external_workflow.workflows",
            "plan_revisions",
            json!(0),
        ),
        (
            "forge_external_workflow.workflows",
            "code_revisions",
            json!(3),
        ),
        ("forge_external_workflow.actions", "generation", json!(1)),
        (
            "forge_external_workflow.actions",
            "checkpoint_generation",
            Value::Null,
        ),
        (
            "forge_external_workflow.plan_approve_overrides",
            "prior_plan_revisions",
            json!(2),
        ),
    ] {
        assert_eq!(
            col_type(table, column, &value),
            Ty::Int4,
            "{table}.{column}"
        );
    }
    for (table, column) in [
        ("forge_external_workflow.workflows", "revision"),
        ("forge_external_workflow.actions", "workflow_revision"),
        (
            "forge_external_workflow.plan_approve_overrides",
            "prior_workflow_revision",
        ),
        (
            "forge_external_workflow.plan_approve_overrides",
            "prior_root_revision",
        ),
    ] {
        assert_eq!(
            col_type(table, column, &json!(1)),
            Ty::Int,
            "{table}.{column}"
        );
    }
    assert_eq!(placeholder(3, Ty::Int4), "$3::integer");
    assert_eq!(placeholder(8, Ty::Int), "$8::bigint");
}

#[test]
fn bind_int4_enforces_i32_bounds_and_preserves_bigint() {
    let mut params: Params = Vec::new();
    bind(&mut params, Ty::Int4, &json!(42)).unwrap();
    bind(&mut params, Ty::Int4, &Value::Null).unwrap();
    bind(&mut params, Ty::Int, &json!(i64::MAX)).unwrap();
    assert_eq!(params.len(), 3);

    let mut overflow: Params = Vec::new();
    assert!(bind(&mut overflow, Ty::Int4, &json!(i64::MAX)).is_err());
}
