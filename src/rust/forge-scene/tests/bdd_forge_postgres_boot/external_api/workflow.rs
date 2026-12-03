//! External workflow scenarios exercised through the public transaction factory.

use super::super::scripted_db::{
    bool_row, uuid_row, BoundParam, ExpectedStatement, TransactionOutcome,
};
use super::{parse_bool_arg, parse_usize_arg, parse_uuid_arg, verify_transaction, World};
use forge_postgres::external_adapter::PgExternalTxFactory;
use forge_postgres::io_client::{StatementKind, TransactionMode};
use forge_postgres::AdapterError;
use forge_scene::bdd::{ensure, Steps};
use forge_work::external_tx::ExternalTxFactory;
use forge_work::WorkError;
use serde_json::json;
use std::sync::Arc;

pub(super) fn external_tx_statements(
    read_only: bool,
    tail: impl IntoIterator<Item = ExpectedStatement>,
) -> Vec<ExpectedStatement> {
    let mut statements = Vec::new();
    if read_only {
        statements.push(ExpectedStatement::execute(
            "SET TRANSACTION READ ONLY",
            vec![],
            0,
        ));
    }
    statements.push(ExpectedStatement::execute(
        "SET LOCAL lock_timeout='4s'",
        vec![],
        0,
    ));
    statements.push(ExpectedStatement::execute(
        "SET LOCAL statement_timeout='10s'",
        vec![],
        0,
    ));
    statements.extend(tail);
    statements
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the external transaction factory can acquire a scripted transaction for owner {}",
            |world: &mut World, args| {
                let owner = args[0].clone();
                world.tx_factory = Some(PgExternalTxFactory::new(
                    Arc::new(world.tx_client.clone()),
                    owner,
                ));
                Ok(())
            },
        )
        .given(
            "the external database can report service scope {} for owner {} project {} profile {} active {}",
            |world: &mut World, args| {
                let enabled = parse_bool_arg(&args[0], "enabled")?;
                let owner = &args[1];
                let project = &args[2];
                let profile = &args[3];
                let active = parse_bool_arg(&args[4], "active")?;
                world.tx_client.expect_tx(
                    TransactionMode::Default,
                    external_tx_statements(
                        true,
                        [ExpectedStatement::optional_row(
                            "SELECT forge_external_workflow_api.service_scope($1,$2,$3,$4) AS enabled",
                            vec![
                                BoundParam::text(owner),
                                BoundParam::text(project),
                                BoundParam::text(profile),
                                BoundParam::Bool(active),
                            ],
                            Some(bool_row("enabled", enabled)),
                        )],
                    ),
                );
                Ok(())
            },
        )
        .given(
            "the external database can admit enqueue for owner {} project {} task {} returning assignment {}",
            |world: &mut World, args| {
                let owner = &args[0];
                let project = &args[1];
                let task_id = parse_uuid_arg(&args[2], "task_id")?;
                let assignment_id = parse_uuid_arg(&args[3], "assignment_id")?;
                world.tx_client.expect_tx(
                    TransactionMode::Default,
                    external_tx_statements(
                        false,
                        [ExpectedStatement::optional_row(
                            "SELECT forge_external_agent_api.enqueue($1,$2,$3) AS assignment_id",
                            vec![
                                BoundParam::text(owner),
                                BoundParam::text(project),
                                BoundParam::Uuid(task_id),
                            ],
                            Some(uuid_row("assignment_id", assignment_id)),
                        )],
                    ),
                );
                Ok(())
            },
        )
        .given(
            "the external database can admit enqueue_v2 for owner {} project {} task {} returning assignment {} and fail context insert {} digest {} with conflict {}",
            |world: &mut World, args| {
                let owner = &args[0];
                let project = &args[1];
                let task_id = parse_uuid_arg(&args[2], "task_id")?;
                let assignment_id = parse_uuid_arg(&args[3], "assignment_id")?;
                let content = &args[4];
                let sha256 = &args[5];
                let conflict = args[6].clone();
                world.tx_client.expect_tx(
                    TransactionMode::Default,
                    external_tx_statements(
                        false,
                        [
                            ExpectedStatement::optional_row(
                                "SELECT forge_external_workflow_api.enqueue_v2($1,$2,$3) AS assignment_id",
                                vec![
                                    BoundParam::text(owner),
                                    BoundParam::text(project),
                                    BoundParam::Uuid(task_id),
                                ],
                                Some(uuid_row("assignment_id", assignment_id)),
                            ),
                            ExpectedStatement::error(
                                "INSERT INTO forge_external_workflow.contexts(assignment_id,content,sha256) VALUES($1,$2,$3)",
                                StatementKind::Execute,
                                vec![
                                    BoundParam::Uuid(assignment_id),
                                    BoundParam::text(content),
                                    BoundParam::text(sha256),
                                ],
                                AdapterError::OutcomeConflict(conflict),
                            ),
                        ],
                    ),
                );
                Ok(())
            },
        )
        .given(
            "the external transaction client can fail acquisition with unavailable reason {}",
            |world: &mut World, args| {
                world
                    .tx_client
                    .expect_acquire_error(AdapterError::Unavailable(args[0].clone()));
                Ok(())
            },
        )
        .when(
            "a read-only external transaction checks service scope for project {} profile {} active {}",
            |world: &mut World, args| {
                let project = args[0].clone();
                let profile = args[1].clone();
                let active = parse_bool_arg(&args[2], "active")?;
                let factory = world
                    .tx_factory
                    .as_ref()
                    .ok_or("external tx factory not initialized")?;
                let mut calls = 0usize;
                let result = factory.run(true, &mut |tx| {
                    calls += 1;
                    let owner = tx.owner().to_string();
                    let enabled = tx.scope_enabled(&project, &profile, active)?;
                    Ok(json!({ "owner": owner, "enabled": enabled }))
                });
                world.tx_callback_calls = calls;
                world.tx_operation = Some("scope_enabled");
                world.tx_result = Some(result);
                Ok(())
            },
        )
        .when(
            "a writable external transaction enqueues project {} task {}",
            |world: &mut World, args| {
                let project = args[0].clone();
                let task_id = parse_uuid_arg(&args[1], "task_id")?;
                let factory = world
                    .tx_factory
                    .as_ref()
                    .ok_or("external tx factory not initialized")?;
                let mut calls = 0usize;
                let result = factory.run(false, &mut |tx| {
                    calls += 1;
                    let assignment_id = tx.enqueue(&project, task_id)?;
                    Ok(json!({ "assignment_id": assignment_id.to_string() }))
                });
                world.tx_callback_calls = calls;
                world.tx_operation = Some("enqueue");
                world.tx_result = Some(result);
                Ok(())
            },
        )
        .when(
            "a writable external transaction enqueues v2 project {} task {} and stores context {} digest {}",
            |world: &mut World, args| {
                let project = args[0].clone();
                let task_id = parse_uuid_arg(&args[1], "task_id")?;
                let content = args[2].clone();
                let sha256 = args[3].clone();
                let factory = world
                    .tx_factory
                    .as_ref()
                    .ok_or("external tx factory not initialized")?;
                let mut calls = 0usize;
                let result = factory.run(false, &mut |tx| {
                    calls += 1;
                    let assignment_id = tx.enqueue_v2(&project, task_id)?;
                    tx.insert_context(assignment_id, &content, &sha256)?;
                    Ok(json!({ "assignment_id": assignment_id.to_string() }))
                });
                world.tx_callback_calls = calls;
                world.tx_operation = Some("enqueue_v2_and_insert_context");
                world.tx_result = Some(result);
                Ok(())
            },
        )
        .then(
            "the external transaction observes owner {} and enabled scope {}",
            |world: &mut World, args| {
                let enabled = parse_bool_arg(&args[1], "enabled")?;
                let expected = json!({
                    "owner": args[0],
                    "enabled": enabled,
                });
                ensure(
                    world.tx_callback_calls == 1 && world.tx_result == Some(Ok(expected.clone())),
                    format!(
                        "expected callback once with {expected}, got calls={} result={:?}",
                        world.tx_callback_calls, world.tx_result
                    ),
                )
            },
        )
        .then(
            "the external transaction returns assignment {}",
            |world: &mut World, args| {
                let expected = json!({ "assignment_id": args[0] });
                ensure(
                    world.tx_callback_calls == 1 && world.tx_result == Some(Ok(expected.clone())),
                    format!(
                        "expected callback once with {expected}, got calls={} result={:?}",
                        world.tx_callback_calls, world.tx_result
                    ),
                )
            },
        )
        .then(
            "the external transaction fails with store conflict {}",
            |world: &mut World, args| {
                let expected = WorkError::store(format!("outcome conflict: {}", args[0]));
                ensure(
                    world.tx_callback_calls == 1 && world.tx_result == Some(Err(expected.clone())),
                    format!(
                        "expected conflict error {expected:?}, got calls={} result={:?}",
                        world.tx_callback_calls, world.tx_result
                    ),
                )
            },
        )
        .then(
            "the external transaction fails with unavailable store message {}",
            |world: &mut World, args| {
                let expected = WorkError::store(format!("database unavailable: {}", args[0]));
                ensure(
                    world.tx_result == Some(Err(expected.clone())),
                    format!(
                        "expected unavailable error {expected:?}, got {:?}",
                        world.tx_result
                    ),
                )
            },
        )
        .then(
            "the external transaction commits {} statements for operation {}",
            |world: &mut World, args| {
                let count = parse_usize_arg(&args[0], "statements")?;
                verify_transaction(&world.tx_client, world.tx_operation, &args[1], TransactionOutcome::Committed, count)
            },
        )
        .then(
            "the external transaction rolls back after {} statements for operation {}",
            |world: &mut World, args| {
                let count = parse_usize_arg(&args[0], "statements")?;
                verify_transaction(&world.tx_client, world.tx_operation, &args[1], TransactionOutcome::RolledBack, count)
            },
        )
        .then(
            "the external transaction callback never runs and {} failed acquisition is recorded",
            |world: &mut World, args| {
                let expected_failed = parse_usize_arg(&args[0], "failed acquisitions")?;
                world.tx_client.verify_consumed()?;
                ensure(
                    world.tx_callback_calls == 0
                        && world.tx_client.acquisitions_ok() == 0
                        && world.tx_client.acquisitions_err() == expected_failed
                        && world.tx_client.transactions().is_empty()
                        && world.tx_client.total_statements() == 0,
                    format!(
                        "expected 0 callback calls and {expected_failed} failed acquisition, got calls={} ok={} err={} txs={:?} stmts={}",
                        world.tx_callback_calls,
                        world.tx_client.acquisitions_ok(),
                        world.tx_client.acquisitions_err(),
                        world.tx_client.transactions(),
                        world.tx_client.total_statements()
                    ),
                )
            },
        )
}
