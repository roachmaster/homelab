//! Offline unit tests for `PgKernelStore` driving scripted `TransactionClient` statements.

use super::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind, NodeRole,
    OrchestrationStatus, StartOrchestrationCommand, SubEventPayload, TransitionAction,
    TransitionCommand, VisibilityBoundary,
};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct ScriptedTx {
    replies: Arc<Mutex<VecDeque<Result<StatementResult, AdapterError>>>>,
    executed_sql: Arc<Mutex<Vec<String>>>,
    committed: Arc<Mutex<usize>>,
    rolled_back: Arc<Mutex<usize>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Arc::new(Mutex::new(VecDeque::new())),
            executed_sql: Arc::new(Mutex::new(Vec::new())),
            committed: Arc::new(Mutex::new(0)),
            rolled_back: Arc::new(Mutex::new(0)),
        }
    }

    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }
}

struct Handle<'a>(&'a ScriptedTx);

impl StatementClient for Handle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.0
            .executed_sql
            .lock()
            .unwrap()
            .push(format!("{:?}: {}", stmt.kind, stmt.sql));
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected statement in ScriptedTx")
    }
}

impl TransactionClient for ScriptedTx {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut handle = Handle(self);
        let mut tx = Tx::new(&mut handle);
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

fn fixture_head_row(corr_id: Uuid, version: i64, last_seq: i64, ts: DateTime<Utc>) -> DatabaseRow {
    let none_uuid: Option<Uuid> = None;
    let none_str: Option<String> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    let owner = "mission-control".to_string();
    let project = "homelab".to_string();
    let kind = "coding_task".to_string();
    let boundary = "internal".to_string();
    let stage = "implement".to_string();
    let status = "queued".to_string();
    let queue: Option<String> = Some("codex:implement".to_string());
    let overview = json!({"branch": "feature/codex"});
    DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &corr_id),
        FixtureColumn::new("parent_correlation_id", Type::UUID, &none_uuid),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("lifecycle_kind", Type::TEXT, &kind),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("current_stage", Type::TEXT, &stage),
        FixtureColumn::new("status", Type::TEXT, &status),
        FixtureColumn::new("assigned_queue", Type::TEXT, &queue),
        FixtureColumn::new("lease_holder", Type::TEXT, &none_str),
        FixtureColumn::new("lease_token", Type::UUID, &none_uuid),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &none_ts),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("last_seq", Type::INT8, &last_seq),
        FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
        FixtureColumn::new("overview", Type::JSONB, &overview),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
    ])
}

#[test]
fn pg_kernel_store_sets_rls_context_commits_start_and_rolls_back_on_cas_conflict() {
    let tx_client = Arc::new(ScriptedTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        tx_client.clone(),
    );
    let corr_id = Uuid::new_v4();
    let start_cmd = StartOrchestrationCommand {
        correlation_id: corr_id,
        parent_correlation_id: None,
        sub_event_id: Uuid::new_v4(),
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        lifecycle_kind: LifecycleKind::CodingTask,
        visibility_boundary: VisibilityBoundary::Internal,
        initial_stage: "implement".into(),
        initial_queue: Some("codex:implement".into()),
        policy_digest: None,
        overview: json!({"branch": "feature/codex"}),
        node_name: "task_admitted".into(),
        actor_id: "operator".into(),
        idempotency_key: "start-1".into(),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        title: "Offline SQL verification".into(),
        base_revision: None,
        metadata: BTreeMap::new(),
    };

    // Script Start: set_config, load_head FOR UPDATE (empty), insert head, insert sub_event.
    tx_client.push(Ok(StatementResult::Affected(1)));
    tx_client.push(Ok(StatementResult::Rows(Vec::new())));
    tx_client.push(Ok(StatementResult::Affected(1)));
    tx_client.push(Ok(StatementResult::Affected(1)));

    let KernelStoreResponse::Committed(started) = store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: 1_796_850_000_000,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert_eq!(started.head.status, OrchestrationStatus::Queued);
    assert_eq!(started.event.node_role, NodeRole::Starting);
    assert!(matches!(
        started.event.payload,
        SubEventPayload::LifecycleStarted { .. }
    ));
    assert_eq!(*tx_client.committed.lock().unwrap(), 1);
    assert_eq!(*tx_client.rolled_back.lock().unwrap(), 0);
    assert!(tx_client.executed_sql.lock().unwrap()[0].contains("set_config('forge.kernel_owner'"));

    // Script stale CAS Transition: set_config, load_head (v=3), idempotency (empty) -> rollback.
    let ts = DateTime::from_timestamp_millis(1_796_850_000_000).unwrap();
    tx_client.push(Ok(StatementResult::Affected(1)));
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_head_row(
        corr_id, 3, 3, ts,
    )])));
    tx_client.push(Ok(StatementResult::Rows(Vec::new())));

    let conflict = store.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "cancel_attempt".into(),
            actor_id: "operator".into(),
            idempotency_key: "cancel-1".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::Cancel {
                reason: "test stale version".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: 1_796_850_005_000,
    });
    assert!(matches!(conflict, Err(KernelError::Conflict(_))));
    assert_eq!(*tx_client.rolled_back.lock().unwrap(), 1);
}
