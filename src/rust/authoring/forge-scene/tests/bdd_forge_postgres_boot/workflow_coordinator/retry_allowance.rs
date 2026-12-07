//! Retry allowance SQL errors preserve the savepoint contract.

use super::{World, PROJECT, ROOT_TASK};
use crate::scripted_db::{BoundParam, ExpectedStatement, TransactionOutcome};
use forge_postgres::error::AdapterError;
use forge_postgres::io_client::StatementKind;
use forge_scene::bdd::{ensure, Steps};
use forge_work::workflow_tx::WorkflowTxFactory;
use forge_work::WorkError;
use serde_json::{json, Value};

fn amended_policy() -> Value {
    json!({
        "version": "forge-repair-v1",
        "max_rounds": 20,
        "max_stagnant_rounds": 20,
        "max_infrastructure_retries": 20,
        "required_hosted_checks": ["check", "pr-fast-gate", "real-browser"],
    })
}

fn expect_allowance_failure(world: &World, state: &str) {
    world.expect_transaction([
        ExpectedStatement::execute("SAVEPOINT retry_allowance_scope", vec![], 0),
        ExpectedStatement::error(
            "SELECT forge_agent.amend_agent_retry_policy($1,$2,$3)",
            StatementKind::Execute,
            vec![
                BoundParam::text(PROJECT),
                BoundParam::Uuid(ROOT_TASK),
                BoundParam::Jsonb(amended_policy()),
            ],
            AdapterError::Sql {
                state: Some(state.into()),
                message: "allowance update failed".into(),
            },
        ),
        ExpectedStatement::execute("ROLLBACK TO SAVEPOINT retry_allowance_scope", vec![], 0),
        ExpectedStatement::execute("RELEASE SAVEPOINT retry_allowance_scope", vec![], 0),
    ]);
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the retry database can return benign allowance SQL state {}",
            |world, args| {
                expect_allowance_failure(world, &args[0]);
                Ok(())
            },
        )
        .given(
            "the retry database can return fatal allowance SQL state {}",
            |world, args| {
                expect_allowance_failure(world, &args[0]);
                Ok(())
            },
        )
        .when(
            "the coordinator applies the retry allowance to the root task",
            |world, _| {
                let result = world.tx_factory().run(false, &mut |tx| {
                    tx.amend_retry_allowance(PROJECT, ROOT_TASK, &amended_policy())?;
                    Ok(Value::Null)
                });
                world.results.push(result);
                Ok(())
            },
        )
        .then(
            "the coordinator completes without a store error",
            |world, _| {
                ensure(
                    world.results == [Ok(Value::Null)],
                    format!("expected success, got {:?}", world.results),
                )
            },
        )
        .then("the coordinator returns store error {}", |world, args| {
            ensure(
                world.results == [Err(WorkError::store(&args[0]))],
                format!("expected store error {}, got {:?}", args[0], world.results),
            )
        })
        .then(
            "the amendment rolls back to its savepoint and the transaction commits",
            |world, _| world.verify_transactions(1, 6, TransactionOutcome::Committed),
        )
        .then(
            "the amendment rolls back to its savepoint and the transaction aborts",
            |world, _| world.verify_transactions(1, 6, TransactionOutcome::RolledBack),
        )
}
