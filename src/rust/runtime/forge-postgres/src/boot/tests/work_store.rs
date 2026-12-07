//! Exercises the real workflow reads through the injected boot transaction provider.

use crate::boot::{register, Config};
use crate::io_client::{
    ScriptedTransactions, StatementKind, StatementResult, Step, TransactionMode,
};
use forge_core::bootstrap::Registry;
use forge_work::{WorkError, WorkReadPort};
use std::sync::Arc;
use uuid::Uuid;

#[test]
fn configured_work_store_fences_scope_and_preserves_missing_task_errors() {
    let config = Config::new("fixture");
    let project = config
        .allowed_projects
        .first()
        .cloned()
        .expect("fixture project");
    let (_, factories) = Registry::new()
        .register(register(config).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let database = Arc::new(ScriptedTransactions::default());
    database.expect(
        TransactionMode::RepeatableRead,
        [Step::new(
            "WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
            StatementKind::Rows,
            3,
            StatementResult::Rows(Vec::new()),
        )],
    );
    let store = factories
        .work_store
        .create_with_transactions(database.clone());
    let task = Uuid::nil();
    assert!(store.get("another-project", task).is_err());
    assert!(database.finished().is_empty());

    let error = store.get(&project, task).unwrap_err();
    assert_eq!(error.to_string(), WorkError::not_found("task").to_string());
    assert_eq!(database.finished(), [false]);
}
