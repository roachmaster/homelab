//! Delivery store scenarios exercised through the public lease API.

use super::super::scripted_db::{jsonb_row, BoundParam, ExpectedStatement, TransactionOutcome};
use super::{
    parse_i32_arg, parse_i64_arg, parse_u16_arg, parse_usize_arg, parse_uuid_arg,
    verify_transaction, World,
};
use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::external_delivery_adapter::PgExternalDeliveryStore;
use forge_postgres::io_client::{StatementKind, TransactionMode};
use forge_postgres::{AdapterError, PgConfig};
use forge_scene::bdd::{ensure, Steps};
use forge_work::publication::external_delivery::{
    DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use serde_json::{json, Value};
use std::sync::Arc;

const ACTION_ID: &str = "00000000-0000-4000-8000-000000000101";
const WORKFLOW_ID: &str = "00000000-0000-4000-8000-000000000909";
const TOKEN_ID: &str = "00000000-0000-4000-8000-000000000202";
const LEASE_UNTIL: &str = "2026-12-04T00:00:00Z";

fn delivery_statements(final_stmt: ExpectedStatement) -> Vec<ExpectedStatement> {
    vec![
        ExpectedStatement::execute("SET LOCAL lock_timeout='5s'", vec![], 0),
        ExpectedStatement::execute("SET LOCAL statement_timeout='10s'", vec![], 0),
        final_stmt,
    ]
}

fn lease_fixture(action_id: &str, generation: i64, token: &str) -> ExternalDeliveryLease {
    ExternalDeliveryLease {
        action_id: action_id.to_string(),
        workflow_id: WORKFLOW_ID.to_string(),
        project_alias: "homelab".to_string(),
        kind: "verify".to_string(),
        generation,
        token: token.to_string(),
        lease_until: LEASE_UNTIL.to_string(),
        request: json!({ "sha": "deadbeef" }),
    }
}

fn checkpoint_payload(status: &str) -> Value {
    json!({
        "status": status,
        "summary": "verified",
    })
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the external delivery store can acquire a scripted session for owner {}",
            |world: &mut World, args| {
                let owner = &args[0];
                let factory = DatabaseSessionFactory::with_provider(
                    PgConfig::new(owner),
                    Arc::new(world.delivery_sessions.clone()),
                );
                let store = PgExternalDeliveryStore::with_sessions(factory, owner)
                    .map_err(|error| error.to_string())?;
                world.delivery_store = Some(store);
                Ok(())
            },
        )
        .given(
            "the delivery database can return a scoped lease for owner {} and worker {} on project {}",
            |world: &mut World, args| {
                let owner = &args[0];
                let worker = &args[1];
                let project = &args[2];
                let lease_doc = json!({
                    "action_id": ACTION_ID,
                    "workflow_id": WORKFLOW_ID,
                    "project_alias": project,
                    "kind": "verify",
                    "generation": 3,
                    "token": TOKEN_ID,
                    "lease_until": LEASE_UNTIL,
                    "request": { "sha": "deadbeef" },
                });
                world.delivery_sessions.expect_tx(
                    TransactionMode::Default,
                    delivery_statements(ExpectedStatement::optional_row(
                        "SELECT to_jsonb(forge_coding_reconciler_api.external_delivery_claim_v3($1, $2))",
                        vec![BoundParam::text(owner), BoundParam::text(worker)],
                        Some(jsonb_row("to_jsonb", &lease_doc)),
                    )),
                );
                Ok(())
            },
        )
        .given(
            "the delivery database can return no row for owner {} and worker {}",
            |world: &mut World, args| {
                let owner = &args[0];
                let worker = &args[1];
                world.delivery_sessions.expect_tx(
                    TransactionMode::Default,
                    delivery_statements(ExpectedStatement::optional_row(
                        "SELECT to_jsonb(forge_coding_reconciler_api.external_delivery_claim_v3($1, $2))",
                        vec![BoundParam::text(owner), BoundParam::text(worker)],
                        None,
                    )),
                );
                Ok(())
            },
        )
        .given(
            "the delivery database can reject renewal of action {} generation {} token {} with stale state {}",
            |world: &mut World, args| {
                let action_id = parse_uuid_arg(&args[0], "action_id")?;
                let generation = parse_i32_arg(&args[1], "generation")?;
                let token = parse_uuid_arg(&args[2], "token")?;
                let state = args[3].clone();
                world.delivery_sessions.expect_tx(
                    TransactionMode::Default,
                    delivery_statements(ExpectedStatement::error(
                        "SELECT to_jsonb(forge_external_workflow_delivery_api.renew($1, $2, $3))",
                        StatementKind::OptionalRow,
                        vec![
                            BoundParam::Uuid(action_id),
                            BoundParam::Int4(generation),
                            BoundParam::Uuid(token),
                        ],
                        AdapterError::Sql {
                            state: Some(state),
                            message: "stale delivery lease".to_string(),
                        },
                    )),
                );
                Ok(())
            },
        )
        .given(
            "the delivery database can confirm checkpoint of action {} generation {} token {} with status {}",
            |world: &mut World, args| {
                let action_id = parse_uuid_arg(&args[0], "action_id")?;
                let generation = parse_i32_arg(&args[1], "generation")?;
                let token = parse_uuid_arg(&args[2], "token")?;
                let status = &args[3];
                let receipt_doc = json!({
                    "status": status,
                    "receipt": "rcpt-42",
                });
                world.delivery_sessions.expect_tx(
                    TransactionMode::Default,
                    delivery_statements(ExpectedStatement::optional_row(
                        "SELECT to_jsonb(forge_external_workflow_delivery_api.checkpoint($1, $2, $3, $4))",
                        vec![
                            BoundParam::Uuid(action_id),
                            BoundParam::Int4(generation),
                            BoundParam::Uuid(token),
                            BoundParam::Jsonb(checkpoint_payload(status)),
                        ],
                        Some(jsonb_row("to_jsonb", &receipt_doc)),
                    )),
                );
                Ok(())
            },
        )
        .given(
            "the delivery session provider can fail acquisition with unavailable reason {}",
            |world: &mut World, args| {
                world
                    .delivery_sessions
                    .expect_acquire_error(AdapterError::Unavailable(args[0].clone()));
                Ok(())
            },
        )
        .when(
            "worker {} claims the next delivery lease",
            |world: &mut World, args| {
                let store = world
                    .delivery_store
                    .as_mut()
                    .ok_or("delivery store not initialized")?;
                world.delivery_operation = Some("claim");
                world.claim_result = Some(store.claim(&args[0]));
                Ok(())
            },
        )
        .when(
            "the worker renews lease action {} generation {} token {}",
            |world: &mut World, args| {
                let generation = parse_i64_arg(&args[1], "generation")?;
                let lease = lease_fixture(&args[0], generation, &args[2]);
                let store = world
                    .delivery_store
                    .as_mut()
                    .ok_or("delivery store not initialized")?;
                world.delivery_operation = Some("renew");
                world.delivery_value_result = Some(store.renew(&lease));
                Ok(())
            },
        )
        .when(
            "the worker checkpoints lease action {} generation {} token {} with status {}",
            |world: &mut World, args| {
                let generation = parse_i64_arg(&args[1], "generation")?;
                let lease = lease_fixture(&args[0], generation, &args[2]);
                let payload = checkpoint_payload(&args[3]);
                let store = world
                    .delivery_store
                    .as_mut()
                    .ok_or("delivery store not initialized")?;
                world.delivery_operation = Some("checkpoint");
                world.delivery_value_result = Some(store.checkpoint(&lease, &payload));
                Ok(())
            },
        )
        .then(
            "the claimed lease carries action {} for project {} at generation {}",
            |world: &mut World, args| {
                let expected_action = &args[0];
                let expected_project = &args[1];
                let expected_generation = parse_i64_arg(&args[2], "generation")?;
                let expected = ExternalDeliveryLease {
                    action_id: expected_action.clone(),
                    workflow_id: WORKFLOW_ID.to_string(),
                    project_alias: expected_project.clone(),
                    kind: "verify".to_string(),
                    generation: expected_generation,
                    token: TOKEN_ID.to_string(),
                    lease_until: LEASE_UNTIL.to_string(),
                    request: json!({ "sha": "deadbeef" }),
                };
                ensure(
                    world.claim_result == Some(Ok(Some(expected.clone()))),
                    format!(
                        "expected claimed lease {expected:?}, got {:?}",
                        world.claim_result
                    ),
                )
            },
        )
        .then("no delivery lease is returned", |world: &mut World, _| {
            ensure(
                world.claim_result == Some(Ok(None)),
                format!("expected Ok(None) lease, got {:?}", world.claim_result),
            )
        })
        .then(
            "the delivery store rejects with status {} and code {}",
            |world: &mut World, args| {
                let status = parse_u16_arg(&args[0], "status")?;
                let code = args[1].clone();
                let expected = DeliveryStoreError::Rejected(status, code);
                ensure(
                    world.delivery_value_result == Some(Err(expected.clone())),
                    format!(
                        "expected rejection {expected:?}, got {:?}",
                        world.delivery_value_result
                    ),
                )
            },
        )
        .then(
            "the confirmed checkpoint receipt reports status {} and receipt {}",
            |world: &mut World, args| {
                let expected = json!({
                    "status": args[0],
                    "receipt": args[1],
                });
                ensure(
                    world.delivery_value_result == Some(Ok(expected.clone())),
                    format!(
                        "expected checkpoint receipt {expected}, got {:?}",
                        world.delivery_value_result
                    ),
                )
            },
        )
        .then(
            "the delivery store reports a local validation error",
            |world: &mut World, _| {
                ensure(
                    matches!(
                        &world.delivery_value_result,
                        Some(Err(DeliveryStoreError::Store(message))) if !message.is_empty()
                    ),
                    format!(
                        "expected local store validation error, got {:?}",
                        world.delivery_value_result
                    ),
                )
            },
        )
        .then(
            "the delivery store reports unavailable failure {}",
            |world: &mut World, args| {
                let expected =
                    DeliveryStoreError::Store(format!("database unavailable: {}", args[0]));
                ensure(
                    world.claim_result == Some(Err(expected.clone())),
                    format!(
                        "expected unavailable error {expected:?}, got {:?}",
                        world.claim_result
                    ),
                )
            },
        )
        .then(
            "the delivery session commits {} statements for operation {}",
            |world: &mut World, args| {
                let count = parse_usize_arg(&args[0], "statements")?;
                verify_transaction(&world.delivery_sessions, world.delivery_operation, &args[1], TransactionOutcome::Committed, count)
            },
        )
        .then(
            "the delivery session rolls back after {} statements for operation {}",
            |world: &mut World, args| {
                let count = parse_usize_arg(&args[0], "statements")?;
                verify_transaction(&world.delivery_sessions, world.delivery_operation, &args[1], TransactionOutcome::RolledBack, count)
            },
        )
        .then(
            "the delivery session provider receives zero database requests",
            |world: &mut World, _| {
                world.delivery_sessions.verify_consumed()?;
                ensure(
                    world.delivery_sessions.acquisitions_ok() == 0
                        && world.delivery_sessions.acquisitions_err() == 0
                        && world.delivery_sessions.transactions().is_empty()
                        && world.delivery_sessions.total_statements() == 0,
                    "expected zero database acquisitions, transactions, and statements",
                )
            },
        )
        .then(
            "the delivery session provider records {} failed acquisition and zero started transactions",
            |world: &mut World, args| {
                let expected_failed = parse_usize_arg(&args[0], "failed acquisitions")?;
                world.delivery_sessions.verify_consumed()?;
                ensure(
                    world.delivery_sessions.acquisitions_ok() == 0
                        && world.delivery_sessions.acquisitions_err() == expected_failed
                        && world.delivery_sessions.transactions().is_empty()
                        && world.delivery_sessions.total_statements() == 0,
                    format!(
                        "expected {expected_failed} failed acquisition with 0 started transactions, got ok={} err={} txs={:?} stmts={}",
                        world.delivery_sessions.acquisitions_ok(),
                        world.delivery_sessions.acquisitions_err(),
                        world.delivery_sessions.transactions(),
                        world.delivery_sessions.total_statements()
                    ),
                )
            },
        )
}
