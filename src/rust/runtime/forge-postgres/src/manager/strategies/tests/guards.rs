//! Read limits, revision requirements, and deletion plans.

use super::super::{Delete, Read, RevisionUpdate};
use crate::manager::{configured_resource, crud_strategy::CrudStrategy, CrudPlan};
use crate::task::{CrudAction, CrudError};
use uuid::Uuid;

#[test]
fn read_strategies_distinguish_exact_lookup_and_bounded_page() {
    let policy = configured_resource("agent_labels", "agent_store").unwrap();
    let id = Uuid::from_u128(1);
    let page = |limit| CrudAction::Read {
        id: None,
        after: Some(id),
        limit,
    };
    assert!(matches!(
        Read::Lookup.prepare(page(None), &policy),
        Err(CrudError::Invalid)
    ));
    assert!(matches!(
        Read::Page.prepare(page(Some(101)), &policy),
        Err(CrudError::Invalid)
    ));
    assert!(
        matches!(Read::Page.prepare(page(Some(25)), &policy), Ok(CrudPlan::Page { after: Some(cursor), limit: 25 }) if cursor == id)
    );
    assert!(
        matches!(Read::Lookup.prepare(CrudAction::Read { id: Some(id), after: None, limit: None }, &policy), Ok(CrudPlan::Lookup { id: result }) if result == id)
    );
}

#[test]
fn update_and_delete_produce_distinct_revision_and_tombstone_plans() {
    let policy = configured_resource("agent_labels", "agent_store").unwrap();
    let id = Uuid::from_u128(2);
    let update = |expected_revision| CrudAction::Update {
        id,
        expected_revision,
        fields: [("label".into(), "changed".into())].into(),
    };
    assert!(matches!(
        RevisionUpdate.prepare(update(0), &policy),
        Err(CrudError::Invalid)
    ));
    assert!(matches!(
        RevisionUpdate.prepare(update(9), &policy),
        Ok(CrudPlan::Update { revision: 9, .. })
    ));
    assert!(matches!(
        Delete::Soft.prepare(CrudAction::Delete { id }, &policy),
        Ok(CrudPlan::Delete { soft: true, .. })
    ));
    assert!(matches!(
        Delete::Hard.prepare(CrudAction::Delete { id }, &policy),
        Ok(CrudPlan::Delete { soft: false, .. })
    ));
}
