//! Verifies the real workflow adapter and its DAO with injected statements.

use crate::io_client::{
    DatabaseRow, FixtureColumn, ScriptedTransactions, StatementKind, StatementResult, Step,
    TransactionMode,
};
use crate::workflow_adapter::PgWorkflowTxFactory;
use forge_work::workflow_tx::WorkflowTxFactory;
use forge_work::WorkError;
use serde_json::json;
use std::sync::Arc;
use tokio_postgres::types::Type;
use uuid::Uuid;

fn workflow_step(lock: bool) -> Step {
    let clause = if lock {
        "WHERE workflow_id=$1 FOR UPDATE"
    } else {
        "WHERE workflow_id=$1) t"
    };
    let doc = json!({"phase": "implement", "enabled": true});
    Step::new(
        clause,
        StatementKind::OptionalRow,
        1,
        StatementResult::OptionalRow(Some(DatabaseRow::fixture(vec![FixtureColumn::new(
            "document",
            Type::JSONB,
            &doc,
        )]))),
    )
}

#[test]
fn native_workflow_dao_binds_transaction_scope_and_preserves_rejection() {
    let client = Arc::new(ScriptedTransactions::default());
    client.expect(
        TransactionMode::Default,
        [
            Step::execute("SET TRANSACTION READ ONLY"),
            Step::execute("SET LOCAL lock_timeout='5s'"),
            Step::execute("SET LOCAL statement_timeout='10s'"),
            workflow_step(false),
        ],
    );
    client.expect(
        TransactionMode::Default,
        [
            Step::execute("SET LOCAL lock_timeout='5s'"),
            Step::execute("SET LOCAL statement_timeout='10s'"),
            workflow_step(true),
        ],
    );
    let factory = PgWorkflowTxFactory::new(client.clone(), "fixture".into(), vec!["app".into()]);
    let mut scope = None;
    let view = factory
        .run(true, &mut |tx| {
            scope = Some(tx.scope_id());
            assert_eq!(tx.owner(), "fixture");
            Ok(tx.workflow(Uuid::nil(), false)?.unwrap())
        })
        .unwrap();
    assert_eq!(view["phase"], "implement");
    let rejected = factory
        .run(false, &mut |tx| {
            assert_ne!(scope, Some(tx.scope_id()));
            assert!(tx.workflow(Uuid::nil(), true)?.is_some());
            Err(WorkError::rejected(409, "not_reviewable"))
        })
        .unwrap_err();
    assert_eq!(
        rejected.to_string(),
        WorkError::rejected(409, "not_reviewable").to_string()
    );
    assert_eq!(client.finished(), [true, false]);
}
