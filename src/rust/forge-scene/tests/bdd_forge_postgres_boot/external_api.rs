//! Public external delivery store and external transaction factory BDD bindings.

use super::scripted_db::{
    bool_row, BoundParam, ExpectedStatement, ScriptedDatabase, TransactionOutcome,
    TransactionRecord,
};
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::external_adapter::PgExternalTxFactory;
use forge_postgres::external_delivery_adapter::PgExternalDeliveryStore;
use forge_postgres::io_client::TransactionMode;
use forge_postgres::PgConfig;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::external_tx::ExternalTxFactory;
use forge_work::publication::external_delivery::{
    DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use forge_work::WorkError;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const FEATURE: &str = include_str!("../../features/forge_postgres_external_api.feature");

#[path = "external_api/delivery.rs"]
mod delivery;
#[path = "external_api/workflow.rs"]
mod workflow;

#[derive(Default)]
struct World {
    delivery_sessions: ScriptedDatabase,
    delivery_store: Option<PgExternalDeliveryStore>,
    claim_result: Option<Result<Option<ExternalDeliveryLease>, DeliveryStoreError>>,
    delivery_value_result: Option<Result<Value, DeliveryStoreError>>,
    delivery_operation: Option<&'static str>,

    tx_client: ScriptedDatabase,
    tx_factory: Option<PgExternalTxFactory>,
    tx_result: Option<Result<Value, WorkError>>,
    tx_callback_calls: usize,
    tx_operation: Option<&'static str>,
}

fn parse_uuid_arg(raw: &str, label: &str) -> Result<Uuid, String> {
    Uuid::parse_str(raw).map_err(|error| format!("invalid {label} uuid `{raw}`: {error}"))
}

fn parse_i32_arg(raw: &str, label: &str) -> Result<i32, String> {
    raw.parse::<i32>()
        .map_err(|error| format!("invalid {label} int `{raw}`: {error}"))
}

fn parse_i64_arg(raw: &str, label: &str) -> Result<i64, String> {
    raw.parse::<i64>()
        .map_err(|error| format!("invalid {label} int `{raw}`: {error}"))
}

fn parse_u16_arg(raw: &str, label: &str) -> Result<u16, String> {
    raw.parse::<u16>()
        .map_err(|error| format!("invalid {label} status `{raw}`: {error}"))
}

fn parse_usize_arg(raw: &str, label: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .map_err(|error| format!("invalid {label} count `{raw}`: {error}"))
}

fn parse_bool_arg(raw: &str, label: &str) -> Result<bool, String> {
    raw.parse::<bool>()
        .map_err(|error| format!("invalid {label} bool `{raw}`: {error}"))
}

fn verify_transaction(
    database: &ScriptedDatabase,
    operation: Option<&str>,
    expected_operation: &str,
    outcome: TransactionOutcome,
    statements: usize,
) -> Result<(), String> {
    database.verify_consumed()?;
    ensure(
        operation == Some(expected_operation),
        format!("expected operation {expected_operation:?}, got {operation:?}"),
    )?;
    ensure(
        database.acquisitions_ok() == 1 && database.acquisitions_err() == 0,
        "expected exactly one successful database acquisition",
    )?;
    let expected = [TransactionRecord {
        mode: TransactionMode::Default,
        outcome,
        statements,
    }];
    let actual = database.transactions();
    ensure(
        actual == expected && database.total_statements() == statements,
        format!("expected transactions {expected:?}, got {actual:?}"),
    )
}

fn steps() -> Steps<World> {
    workflow::bind(delivery::bind(Steps::new()))
}

#[test]
fn forge_postgres_external_api_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_postgres_external_api.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 10);
}

#[test]
fn scripted_db_rejects_unexpected_and_unconsumed_statements() {
    // 1. Unexpected session acquisition fails closed.
    let empty_sessions = ScriptedDatabase::default();
    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("alice"),
        Arc::new(empty_sessions.clone()),
    );
    let mut store = PgExternalDeliveryStore::with_sessions(factory, "alice").unwrap();
    assert!(matches!(
        store.claim("worker-unexpected"),
        Err(DeliveryStoreError::Store(_))
    ));
    assert!(empty_sessions.verify_consumed().is_err());

    // 2. Unexpected statement mid-transaction rolls back and fails verification.
    let short_sessions = ScriptedDatabase::default();
    short_sessions.expect_tx(
        TransactionMode::Default,
        [ExpectedStatement::execute(
            "SET LOCAL lock_timeout='5s'",
            vec![],
            0,
        )],
    );
    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("alice"),
        Arc::new(short_sessions.clone()),
    );
    let mut store = PgExternalDeliveryStore::with_sessions(factory, "alice").unwrap();
    assert!(matches!(
        store.claim("worker-short"),
        Err(DeliveryStoreError::Store(_))
    ));
    assert_eq!(
        short_sessions.transactions(),
        vec![TransactionRecord {
            mode: TransactionMode::Default,
            outcome: TransactionOutcome::RolledBack,
            statements: 1,
        }]
    );
    assert!(short_sessions.verify_consumed().is_err());

    // 3. Extra unconsumed statement in a transaction fails verification.
    let extra_tx = ScriptedDatabase::default();
    extra_tx.expect_tx(
        TransactionMode::Default,
        workflow::external_tx_statements(
            true,
            [
                ExpectedStatement::optional_row(
                    "SELECT forge_external_workflow_api.service_scope($1,$2,$3,$4) AS enabled",
                    vec![
                        BoundParam::text("alice"),
                        BoundParam::text("homelab"),
                        BoundParam::text("muse-db"),
                        BoundParam::Bool(true),
                    ],
                    Some(bool_row("enabled", true)),
                ),
                ExpectedStatement::execute("SELECT 1", vec![], 0),
            ],
        ),
    );
    let tx_factory = PgExternalTxFactory::new(Arc::new(extra_tx.clone()), "alice".to_string());
    let outcome = tx_factory.run(true, &mut |tx| {
        let enabled = tx.scope_enabled("homelab", "muse-db", true)?;
        Ok(json!({ "enabled": enabled }))
    });
    assert_eq!(outcome, Ok(json!({ "enabled": true })));
    assert!(extra_tx.verify_consumed().is_err());
}
