//! Main-pipeline PostgreSQL proof for schema changes and catalog-guarded deletion.

#![cfg(feature = "test-support")]

use forge_core::{bootstrap::Registry, provider::Factory, task::Task};
use forge_postgres::boot::{register_admin, AdminConfig, AdminGrant};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::task::{
    AdminAction, AdminColumn, AdminColumnType, AdminError, AdminInput, AdminKeyValue,
    AdminOperation, AdminOutcome, AdminRequest, AdminTarget,
};

#[test]
fn native_admin_preserves_schema_changes_composite_keys_and_cascade_protection() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(cluster.admin_exec(&[
        "CREATE ROLE forge_admin_fixture LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION",
        "GRANT CONNECT ON DATABASE forge_agent TO forge_admin_fixture",
        "CREATE SCHEMA mcp_admin_fixture AUTHORIZATION forge_admin_fixture",
    ], false)).unwrap();
    let target = AdminTarget {
        schema: "mcp_admin_fixture".into(),
        table: "notes".into(),
    };
    let connection = format!(
        "host={} dbname=forge_agent user=forge_admin_fixture",
        cluster.root.display()
    )
    .parse()
    .unwrap();
    let config = AdminConfig::new(
        connection,
        None,
        vec![AdminGrant {
            subject: "fixture:ddl".into(),
            target: target.clone(),
            operations: [
                AdminOperation::CreateTable,
                AdminOperation::AddColumn,
                AdminOperation::DeleteRow,
            ]
            .into(),
        }],
    )
    .unwrap();
    let task = Registry::new()
        .register(register_admin(config))
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    let run = |action| {
        task.run(AdminInput {
            subject: "fixture:ddl".into(),
            request: AdminRequest {
                target: target.clone(),
                action,
            },
        })
    };
    let column = |name: &str, kind| AdminColumn {
        name: name.into(),
        kind,
        identity: false,
        not_null: true,
    };
    assert_eq!(
        run(AdminAction::CreateTable {
            columns: vec![
                column("id", AdminColumnType::Bigint),
                column("region", AdminColumnType::Text)
            ],
            primary_key: vec!["id".into(), "region".into()],
        }),
        Ok(AdminOutcome::TableCreated)
    );
    assert_eq!(
        run(AdminAction::AddColumn {
            column: column("label", AdminColumnType::Text)
        }),
        Ok(AdminOutcome::ColumnAdded)
    );

    runtime
        .block_on(cluster.admin_exec(
            &["INSERT INTO mcp_admin_fixture.notes VALUES (42, 'north', 'a'), (42, 'south', 'b')"],
            false,
        ))
        .unwrap();
    let delete = |region: &str| AdminAction::DeleteRow {
        key: [
            ("id".into(), AdminKeyValue::Integer(42)),
            ("region".into(), AdminKeyValue::Text(region.into())),
        ]
        .into(),
    };
    assert!(matches!(
        run(AdminAction::DeleteRow {
            key: [("id".into(), AdminKeyValue::Integer(42))].into()
        }),
        Err(AdminError::Invalid(_))
    ));
    assert_eq!(
        run(delete("north")),
        Ok(AdminOutcome::RowDeleted(Some(
            [
                ("id".into(), "42".into()),
                ("region".into(), "north".into()),
            ]
            .into()
        )))
    );
    assert_eq!(run(delete("north")), Ok(AdminOutcome::RowDeleted(None)));
    runtime.block_on(cluster.admin_exec(&[
        "CREATE TABLE mcp_admin_fixture.dependent (id bigint, region text, FOREIGN KEY (id, region) REFERENCES mcp_admin_fixture.notes (id, region) ON DELETE CASCADE)",
        "INSERT INTO mcp_admin_fixture.dependent VALUES (42, 'south')",
    ], false)).unwrap();
    assert_eq!(
        run(delete("south")),
        Err(AdminError::Invalid(
            "delete requires a table without RLS or dependent delete actions"
        ))
    );
    let remaining: Vec<String> = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .query(
                "SELECT region FROM mcp_admin_fixture.notes ORDER BY region",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get(0))
            .collect()
    });
    assert_eq!(remaining, ["south"]);
}
