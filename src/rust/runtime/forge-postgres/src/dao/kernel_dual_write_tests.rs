//! Offline scripted transaction tests verifying single-Tx dual-write commit & rollback.

use super::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use crate::io_client::{
    complete_transaction, DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    build_coding_claim_spec, build_coding_start, CodingStartSpec, KernelError, KernelStoreRequest,
    KernelStoreResponse, VisibilityBoundary,
};
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct ScriptedDualTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    committed: Mutex<usize>,
    rolled_back: Mutex<usize>,
}

impl ScriptedDualTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            committed: Mutex::new(0),
            rolled_back: Mutex::new(0),
        }
    }

    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }
}

struct Handle<'a>(&'a ScriptedDualTx);

impl StatementClient for Handle<'_> {
    fn execute(&mut self, _stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected statement in ScriptedDualTx")
    }
}

impl TransactionClient for ScriptedDualTx {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut h = Handle(self);
        let mut tx = Tx::new(&mut h);
        match body(&mut tx) {
            Ok(()) => {
                *self.committed.lock().unwrap() += 1;
                Ok(())
            }
            Err(err) => {
                *self.rolled_back.lock().unwrap() += 1;
                Err(err)
            }
        }
    }
}

fn head_row(
    corr_id: Uuid,
    status: &str,
    queue: Option<&str>,
    lease_token: Option<Uuid>,
    lease_exp: Option<DateTime<Utc>>,
    ts: DateTime<Utc>,
) -> DatabaseRow {
    let none_uuid: Option<Uuid> = None;
    let none_str: Option<String> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    let owner = "leo".to_string();
    let project = "homelab".to_string();
    let kind = "coding_task".to_string();
    let boundary = "internal".to_string();
    let stage = "implement".to_string();
    let status_s = status.to_string();
    let queue_opt = queue.map(str::to_string);
    let holder_opt = lease_token.map(|_| "worker-1".to_string());
    let overview = json!({"mode": "implement"});
    DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &corr_id),
        FixtureColumn::new("parent_correlation_id", Type::UUID, &none_uuid),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("lifecycle_kind", Type::TEXT, &kind),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("current_stage", Type::TEXT, &stage),
        FixtureColumn::new("status", Type::TEXT, &status_s),
        FixtureColumn::new("assigned_queue", Type::TEXT, &queue_opt),
        FixtureColumn::new("lease_holder", Type::TEXT, &holder_opt),
        FixtureColumn::new("lease_token", Type::UUID, &lease_token),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &lease_exp),
        FixtureColumn::new("version", Type::INT8, &1i64),
        FixtureColumn::new("last_seq", Type::INT8, &1i64),
        FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
        FixtureColumn::new("overview", Type::JSONB, &overview),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
    ])
}

#[test]
fn execute_in_tx_commits_legacy_and_kernel_writes_or_rolls_back_both_on_conflict() {
    let client = Arc::new(ScriptedDualTx::new());
    let task_id = Uuid::new_v4();
    let ev_id = Uuid::new_v4();
    let ts = Utc::now();

    // Transaction 1: legacy INSERT + execute_in_tx(Start) commits atomically.
    client.push(Ok(StatementResult::Affected(1))); // legacy coding_tasks insert
    client.push(Ok(StatementResult::Affected(1))); // set_config RLS
    client.push(Ok(StatementResult::Rows(vec![]))); // load_head_tx -> None
    client.push(Ok(StatementResult::Affected(1))); // insert_artifact_tx
    client.push(Ok(StatementResult::Affected(1))); // insert orchestrations
    client.push(Ok(StatementResult::Affected(1))); // insert sub_events
    client.push(Ok(StatementResult::Affected(1))); // insert outbox

    let (start_cmd, start_art, start_wakeup) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: ev_id,
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Atomic dual-write".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "Prompt".into(),
        acceptance_criteria: "Criteria".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-atomic".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();

    complete_transaction(
        |tx| {
            tx.execute_count("INSERT INTO forge_agent.coding_tasks DEFAULT VALUES", &[])?;
            let resp = PgKernelStore::execute_in_tx(
                tx,
                "leo",
                VisibilityBoundary::Internal,
                KernelStoreRequest::Start {
                    command: start_cmd,
                    artifact: start_art,
                    wakeup: Some(start_wakeup),
                    now_unix_ms: ts.timestamp_millis(),
                },
            )
            .map_err(|e| AdapterError::OutcomeConflict(e.to_string()))?;
            assert!(matches!(resp, KernelStoreResponse::Committed(_)));
            Ok(())
        },
        |cb| client.execute(TransactionMode::Default, cb),
    )
    .unwrap();
    assert_eq!(*client.committed.lock().unwrap(), 1);
    assert_eq!(*client.rolled_back.lock().unwrap(), 0);

    // Transaction 2: kernel ClaimById conflict rolls back both legacy and kernel writes.
    let active_tok = Uuid::new_v4();
    let future_exp = ts + chrono::Duration::seconds(300);
    client.push(Ok(StatementResult::Affected(1))); // legacy claim
    client.push(Ok(StatementResult::Affected(1))); // set_config RLS
    client.push(Ok(StatementResult::Rows(vec![head_row(
        task_id,
        "leased",
        Some("coding.codex"),
        Some(active_tok),
        Some(future_exp),
        ts,
    )]))); // load_head_tx -> already leased & not expired
    client.push(Ok(StatementResult::Rows(vec![]))); // find_event_by_idempotency_tx -> None

    let err = complete_transaction(
        |tx| {
            tx.execute_count("UPDATE forge_agent.coding_attempts SET phase='running'", &[])?;
            let spec = build_coding_claim_spec(
                "codex",
                "worker-2",
                Uuid::new_v4(),
                Uuid::new_v4(),
                60,
                ts.timestamp_millis(),
            );
            match PgKernelStore::execute_in_tx(
                tx,
                "leo",
                VisibilityBoundary::Internal,
                KernelStoreRequest::ClaimById {
                    correlation_id: task_id,
                    spec,
                },
            ) {
                Err(KernelError::Conflict(msg)) => Err::<(), _>(AdapterError::OutcomeConflict(msg)),
                other => panic!("expected Conflict, got {other:?}"),
            }
        },
        |cb| client.execute(TransactionMode::Default, cb),
    )
    .expect_err("conflict must roll back outer transaction");
    assert!(matches!(err, AdapterError::OutcomeConflict(_)));
    assert_eq!(*client.committed.lock().unwrap(), 1);
    assert_eq!(*client.rolled_back.lock().unwrap(), 1);
}
