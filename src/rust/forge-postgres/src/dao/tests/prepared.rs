//! Owner, visibility, key, and revision predicates survive SQL preparation.

use super::super::execute::prepare;
use crate::io_client::CrudParameter;
use crate::manager::{configured_resource, CrudPlan};
use uuid::Uuid;

#[test]
fn update_values_remain_bound_and_tombstones_stay_hidden() {
    let policy = configured_resource("agent_labels", "agent_store").unwrap();
    let id = Uuid::from_u128(8);
    let body = "label with ' quotes";
    let (sql, params, _) = prepare(
        &policy,
        "alice",
        CrudPlan::Update {
            id,
            revision: 4,
            fields: [("label".into(), body.into())].into(),
        },
    )
    .unwrap();
    assert!(sql.contains(
        "\"owner_id\" = $1 AND \"deleted_at\" IS NULL AND \"id\" = $2 AND \"revision\" = $3"
    ));
    assert!(sql.contains("\"label\" = $4"));
    assert!(!sql.contains(body));
    assert_eq!(
        params,
        [
            CrudParameter::Text("alice".into()),
            CrudParameter::Id(id),
            CrudParameter::Number(4),
            CrudParameter::Text(body.into())
        ]
    );
}
