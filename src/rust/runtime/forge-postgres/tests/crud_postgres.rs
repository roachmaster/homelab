//! Main-pipeline contract for CRUD against an owned disposable PostgreSQL 16 fixture.

#![cfg(feature = "test-support")]

use forge_core::{bootstrap::Registry, provider::Factory, task::Task};
use forge_postgres::boot::{register_crud, CrudConfig, CrudGrant};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::task::{
    CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome, CrudRequest,
};
use uuid::Uuid;

#[test]
fn native_crud_preserves_owner_scope_revision_and_soft_delete() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(cluster.admin_exec(&[
        "CREATE ROLE forge_crud_fixture LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION",
        "GRANT CONNECT ON DATABASE forge_agent TO forge_crud_fixture",
        "CREATE TABLE forge_agent.agent_labels (id uuid PRIMARY KEY, owner_id text NOT NULL, revision bigint NOT NULL, deleted_at timestamptz, label text NOT NULL CHECK (octet_length(label) <= 1024))",
        "GRANT USAGE ON SCHEMA forge_agent TO forge_crud_fixture",
        "GRANT SELECT, INSERT, UPDATE ON forge_agent.agent_labels TO forge_crud_fixture",
    ], false)).unwrap();
    let connection = format!(
        "host={} dbname=forge_agent user=forge_crud_fixture",
        cluster.root.display()
    )
    .parse()
    .unwrap();
    let grants = ["alice", "bob"]
        .map(|owner| CrudGrant {
            subject: format!("fixture:{owner}"),
            resource: "agent_labels".into(),
            owner: owner.into(),
            operations: [
                CrudOperation::Create,
                CrudOperation::Read,
                CrudOperation::Update,
                CrudOperation::Delete,
            ]
            .into(),
        })
        .into();
    let group = register_crud(CrudConfig::new("agent_store", connection, None, grants).unwrap());
    let task = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    let id = Uuid::from_u128(123);
    let run = |owner: &str, action| {
        task.run(CrudInput {
            subject: format!("fixture:{owner}"),
            request: CrudRequest {
                resource: "agent_labels".into(),
                action,
            },
        })
    };
    let read = || CrudAction::Read {
        id: Some(id),
        after: None,
        limit: None,
    };
    let update = |expected_revision| CrudAction::Update {
        id,
        expected_revision,
        fields: [("label".into(), "changed".into())].into(),
    };
    let created = run(
        "alice",
        CrudAction::Create {
            id,
            fields: [("label".into(), "first".into())].into(),
        },
    );
    assert!(
        matches!(&created, Ok(CrudOutcome::Created(row)) if row.revision == 1),
        "create failed after provisioning the scoped role: {created:?}"
    );
    assert_eq!(run("bob", read()), Ok(CrudOutcome::Read(vec![])));
    assert_eq!(
        run("bob", CrudAction::Delete { id }),
        Ok(CrudOutcome::Deleted(None))
    );
    assert_eq!(run("bob", update(1)), Err(CrudError::Conflict));
    assert!(matches!(run("alice", update(1)), Ok(CrudOutcome::Updated(row)) if row.revision == 2));
    assert_eq!(run("alice", update(1)), Err(CrudError::Conflict));
    assert_eq!(
        run("alice", CrudAction::Delete { id }),
        Ok(CrudOutcome::Deleted(Some(id)))
    );
    assert_eq!(run("alice", read()), Ok(CrudOutcome::Read(vec![])));
    assert_eq!(run("alice", update(3)), Err(CrudError::Conflict));

    let (owner, revision, deleted, label): (String, i64, bool, String) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin.query_one(
            "SELECT owner_id, revision, deleted_at IS NOT NULL, label FROM forge_agent.agent_labels WHERE id=$1",
            &[&id],
        ).await.unwrap();
        (row.get(0), row.get(1), row.get(2), row.get(3))
    });
    assert_eq!(
        (owner.as_str(), revision, deleted, label.as_str()),
        ("alice", 3, true, "changed")
    );
}
