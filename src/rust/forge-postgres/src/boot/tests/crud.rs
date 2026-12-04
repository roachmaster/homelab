//! The CRUD registrar freezes validated grants and defers all database effects.

use crate::boot::{register_crud, CrudConfig, CrudGrant};
use crate::task::CrudOperation;
use forge_core::{bootstrap::Registry, provider::Factory};

fn grant() -> CrudGrant {
    CrudGrant {
        subject: "static:reader".into(),
        resource: "agent_labels".into(),
        owner: "alice".into(),
        operations: [CrudOperation::Read].into(),
    }
}

#[test]
fn rejects_ambiguous_grants_and_unknown_connection_profiles() {
    let connection: tokio_postgres::Config = "host=/unavailable dbname=forge_agent user=agent"
        .parse()
        .unwrap();
    assert!(CrudConfig::new(
        "agent_store",
        connection.clone(),
        None,
        vec![grant(), grant()]
    )
    .is_err());
    assert!(CrudConfig::new("other", connection, None, vec![grant()]).is_err());
}

#[test]
fn freezes_and_constructs_an_authorized_task_without_connecting() {
    let connection = "host=/unavailable dbname=forge_agent user=agent"
        .parse()
        .unwrap();
    let config = CrudConfig::new("agent_store", connection, None, vec![grant()]).unwrap();
    let frozen = Registry::new()
        .register(register_crud(config))
        .unwrap()
        .freeze()
        .unwrap();
    let task = frozen.into_factories().1.create().unwrap();
    assert!(task.admits("static:reader", CrudOperation::Read));
    assert!(!task.admits("static:reader", CrudOperation::Delete));
}
