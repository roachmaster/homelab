//! Administration SQL keeps exact-key checks and bound values in the DAO.

use crate::dao::admin::prepare;
use crate::io_client::AdminExecution;
use crate::manager::AdminPlan;
use crate::task::{AdminAction, AdminError, AdminKeyValue};

fn plan() -> crate::io_client::ExactDelete {
    let operation = prepare(AdminPlan {
        target: "\"app\".\"notes\"".into(),
        action: AdminAction::DeleteRow {
            key: [
                ("id".into(), AdminKeyValue::Integer(42)),
                ("region".into(), AdminKeyValue::Text("north'west".into())),
            ]
            .into(),
        },
    })
    .unwrap();
    match operation {
        AdminExecution::Delete(plan) => plan,
        _ => panic!("expected locked delete"),
    }
}

#[test]
fn rejects_unsafe_catalog_and_incomplete_or_wrong_key() {
    assert_eq!(
        plan().require_safe(false),
        Err(AdminError::Invalid(
            "delete requires a table without RLS or dependent delete actions"
        ))
    );
    assert!(matches!(
        plan().bind(vec![("id".into(), "bigint".into())]),
        Err(AdminError::Invalid(_))
    ));
    assert!(matches!(
        plan().bind(vec![
            ("id".into(), "bigint".into()),
            ("owner".into(), "text".into())
        ]),
        Err(AdminError::Invalid(_))
    ));
    assert!(matches!(
        plan().bind(vec![
            ("id".into(), "bigint".into()),
            ("region".into(), "custom_type".into())
        ]),
        Err(AdminError::Invalid("unsupported primary-key column type"))
    ));
}

#[test]
fn composite_keys_are_bound_in_catalog_order() {
    let plan = plan();
    assert_eq!(
        plan.lock_sql,
        "LOCK TABLE ONLY \"app\".\"notes\" IN ROW EXCLUSIVE MODE"
    );
    let bound = plan
        .bind(vec![
            ("region".into(), "text".into()),
            ("id".into(), "bigint".into()),
        ])
        .unwrap();
    assert_eq!(bound.names, ["region", "id"]);
    assert_eq!(bound.values, ["north'west", "42"]);
    assert_eq!(bound.sql, "DELETE FROM ONLY \"app\".\"notes\" WHERE \"region\" = $1::text::pg_catalog.text AND \"id\" = $2::text::pg_catalog.int8 RETURNING \"region\"::text, \"id\"::text");
}
