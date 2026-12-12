//! Offline unit tests for `PgKernelStore` driving scripted `TransactionClient` statements.

use super::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::kernel::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    NodeRole, OrchestrationStatus, StartOrchestrationCommand, SubEventPayload, TransitionAction,
    TransitionCommand, UsageMetrics, VisibilityBoundary,
};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct ScriptedTx {
    replies: Arc<Mutex<VecDeque<Result<StatementResult, AdapterError>>>>,
    executed_sql: Arc<Mutex<Vec<String>>>,
    modes: Arc<Mutex<Vec<TransactionMode>>>,
    committed: Arc<Mutex<usize>>,
    rolled_back: Arc<Mutex<usize>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Arc::new(Mutex::new(VecDeque::new())),
            executed_sql: Arc::new(Mutex::new(Vec::new())),
            modes: Arc::new(Mutex::new(Vec::new())),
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
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.modes.lock().unwrap().push(mode);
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

fn fixture_leased_head_row(
    corr_id: Uuid,
    version: i64,
    last_seq: i64,
    holder: &str,
    lease_token: Uuid,
    lease_expires_at: DateTime<Utc>,
    ts: DateTime<Utc>,
) -> DatabaseRow {
    let none_uuid: Option<Uuid> = None;
    let none_str: Option<String> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    let owner = "mission-control".to_string();
    let project = "homelab".to_string();
    let kind = "coding_task".to_string();
    let boundary = "internal".to_string();
    let stage = "implement".to_string();
    let status = "leased".to_string();
    let queue: Option<String> = Some("codex:implement".to_string());
    let holder_opt: Option<String> = Some(holder.to_string());
    let token_opt: Option<Uuid> = Some(lease_token);
    let exp_opt: Option<DateTime<Utc>> = Some(lease_expires_at);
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
        FixtureColumn::new("lease_holder", Type::TEXT, &holder_opt),
        FixtureColumn::new("lease_token", Type::UUID, &token_opt),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &exp_opt),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("last_seq", Type::INT8, &last_seq),
        FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
        FixtureColumn::new("overview", Type::JSONB, &overview),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
    ])
}

struct FixtureSubEvent<'a> {
    corr_id: Uuid,
    seq: i64,
    sub_event_id: Uuid,
    node_name: &'a str,
    actor_id: &'a str,
    idempotency_key: &'a str,
    payload: &'a SubEventPayload,
    ts: DateTime<Utc>,
}

fn fixture_sub_event_row(ev: FixtureSubEvent<'_>) -> DatabaseRow {
    let role = ev.payload.node_role().as_str().to_string();
    let kind = ev.payload.node_kind().to_string();
    let node_name = ev.node_name.to_string();
    let actor_id = ev.actor_id.to_string();
    let idempotency_key = ev.idempotency_key.to_string();
    let causation_ids: Vec<Uuid> = Vec::new();
    let artifact_sha256: Option<String> = None;
    let payload_json = ev.payload.to_json_value();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &ev.corr_id),
        FixtureColumn::new("seq", Type::INT8, &ev.seq),
        FixtureColumn::new("sub_event_id", Type::UUID, &ev.sub_event_id),
        FixtureColumn::new("node_role", Type::TEXT, &role),
        FixtureColumn::new("node_kind", Type::TEXT, &kind),
        FixtureColumn::new("node_name", Type::TEXT, &node_name),
        FixtureColumn::new("actor_id", Type::TEXT, &actor_id),
        FixtureColumn::new("idempotency_key", Type::TEXT, &idempotency_key),
        FixtureColumn::new("causation_ids", Type::UUID_ARRAY, &causation_ids),
        FixtureColumn::new("artifact_sha256", Type::TEXT, &artifact_sha256),
        FixtureColumn::new("payload", Type::JSONB, &payload_json),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ev.ts),
    ])
}

#[test]
fn outbox_rls_migration_enforces_boundary_isolation_and_preserves_0083_and_required_migration() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let sql_dir = repo_root.join("src/resources/deploy/mission-control/sql");
    let apply_sql = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let mig_0084_path = sql_dir.join("migrations/0084_fsm_kernel_outbox_boundary_rls.sql");
    let mig_0084 = std::fs::read_to_string(&mig_0084_path).unwrap_or_else(|e| {
        panic!(
            "expected migration 0084 at {}: {e}",
            mig_0084_path.display()
        )
    });
    let verify_sql =
        std::fs::read_to_string(sql_dir.join("management/verify-fsm-event-kernel.sql")).unwrap();

    // Migration 0084 must be wired into apply.sql after 0083, and REQUIRED_MIGRATION stays at 83 (Slice 2).
    let pos_83 = apply_sql
        .find("migrations/0083_fsm_event_kernel.sql")
        .expect("0083 wired in apply.sql");
    let pos_84 = apply_sql
        .find("migrations/0084_fsm_kernel_outbox_boundary_rls.sql")
        .expect("0084 wired in apply.sql");
    assert!(pos_84 > pos_83, "0084 must run after 0083");
    assert!(apply_sql.contains("VALUES(84,'fsm_kernel_outbox_boundary_rls')"));
    assert_eq!(crate::dao::schema_admission::REQUIRED_MIGRATION, 83);

    // 0084 must replace outbox_owner_isolation with a boundary-enforcing policy via orchestrations.
    assert!(
        mig_0084.contains("DROP POLICY IF EXISTS outbox_owner_isolation ON forge_kernel.outbox")
    );
    assert!(mig_0084.contains("CREATE POLICY outbox_boundary_isolation ON forge_kernel.outbox"));
    assert!(mig_0084.contains("forge_kernel.orchestrations"));
    assert!(mig_0084.contains("forge.kernel_owner"));
    assert!(mig_0084.contains("forge.kernel_boundary"));
    // Verify script checks migration 84 and the boundary-enforcing outbox policy.
    assert!(verify_sql.contains("version = 84"));
    assert!(verify_sql.contains("outbox_boundary_isolation"));
    assert!(verify_sql.contains("forge.kernel_boundary"));
}

#[test]
fn pg_kernel_store_claim_next_replays_lost_claim_before_candidate_selection() {
    let tx_client = Arc::new(ScriptedTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        tx_client.clone(),
    );

    let corr_id = Uuid::new_v4();
    let sub_event_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let t0 = 1_796_850_000_000i64;
    let ts = DateTime::from_timestamp_millis(t0).unwrap();
    let exp = DateTime::from_timestamp_millis(t0 + 60_000).unwrap();

    let leased_payload = SubEventPayload::StageLeased {
        stage: "implement".into(),
        queue: "codex:implement".into(),
        holder: "worker-1".into(),
        lease_token,
        lease_ttl_secs: 60,
    };

    // Case 1: Identical ClaimSpec retry before lease expiry hits sub_event_id replay lookup first
    // and loads the head without running the FOR UPDATE SKIP LOCKED candidate query.
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_sub_event_row(
        FixtureSubEvent {
            corr_id,
            seq: 2,
            sub_event_id,
            node_name: "claim_1",
            actor_id: "worker-1",
            idempotency_key: "claim-key-1",
            payload: &leased_payload,
            ts,
        },
    )]))); // find_event_by_sub_event_id_tx
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_leased_head_row(
        corr_id,
        2,
        2,
        "worker-1",
        lease_token,
        exp,
        ts,
    )]))); // load_head_tx

    let spec = ClaimSpec {
        queue: "codex:implement".into(),
        holder: "worker-1".into(),
        lease_token,
        sub_event_id,
        node_name: "claim_1".into(),
        idempotency_key: "claim-key-1".into(),
        lease_ttl_secs: 60,
        now_unix_ms: t0 + 5_000,
    };

    let KernelStoreResponse::Claimed(Some(replayed)) = store
        .execute(KernelStoreRequest::ClaimNext(spec.clone()))
        .unwrap()
    else {
        panic!("expected Claimed(Some) replay on lost-claim retry");
    };
    assert!(replayed.replayed);
    assert_eq!(replayed.head.correlation_id, corr_id);
    assert_eq!(replayed.event.sub_event_id, sub_event_id);
    assert_eq!(replayed.event.payload, leased_payload);
    {
        let sqls = tx_client.executed_sql.lock().unwrap();
        assert!(
            sqls[1].contains("FROM forge_kernel.sub_events") && sqls[1].contains("sub_event_id"),
            "first claim query must look up existing sub_event_id for replay; saw: {}",
            sqls[1]
        );
        assert!(
            !sqls.iter().any(|s| s.contains("FOR UPDATE SKIP LOCKED")),
            "replay by sub_event_id must not fall through to FOR UPDATE SKIP LOCKED"
        );
    }

    // Case 2: Reusing a committed sub_event_id with a mismatched idempotency_key must Conflict.
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_sub_event_row(
        FixtureSubEvent {
            corr_id,
            seq: 2,
            sub_event_id,
            node_name: "claim_1",
            actor_id: "worker-1",
            idempotency_key: "claim-key-1",
            payload: &leased_payload,
            ts,
        },
    )])));
    let mut bad_spec = spec.clone();
    bad_spec.idempotency_key = "different-key".into();
    let conflict = store.execute(KernelStoreRequest::ClaimNext(bad_spec));
    assert!(matches!(conflict, Err(KernelError::Conflict(_))));

    // Case 3: Retry with a fresh sub_event_id but identical (holder, lease_token, idempotency_key)
    // falls through sub_event_id lookup to the candidate query, which includes and prioritizes
    // the active lease so it reaches find_event_by_idempotency_tx and replays.
    tx_client.executed_sql.lock().unwrap().clear();
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // find_event_by_sub_event_id_tx miss
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_leased_head_row(
        corr_id,
        2,
        2,
        "worker-1",
        lease_token,
        exp,
        ts,
    )]))); // candidate query returns already-leased row
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_sub_event_row(
        FixtureSubEvent {
            corr_id,
            seq: 2,
            sub_event_id,
            node_name: "claim_1",
            actor_id: "worker-1",
            idempotency_key: "claim-key-1",
            payload: &leased_payload,
            ts,
        },
    )]))); // find_event_by_idempotency_tx hit

    let mut fresh_id_retry = spec;
    fresh_id_retry.sub_event_id = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(replayed_by_lease)) = store
        .execute(KernelStoreRequest::ClaimNext(fresh_id_retry))
        .unwrap()
    else {
        panic!("expected Claimed(Some) replay via active-lease candidate query");
    };
    assert!(replayed_by_lease.replayed);
    assert_eq!(replayed_by_lease.head.correlation_id, corr_id);
    assert_eq!(replayed_by_lease.event.sub_event_id, sub_event_id);
    {
        let sqls = tx_client.executed_sql.lock().unwrap();
        assert!(
            sqls[2].contains("status = 'leased' AND lease_holder = $4 AND lease_token = $5"),
            "candidate query must include and prioritize already-leased-by-same-claim rows; saw: {}",
            sqls[2]
        );
    }
}

#[test]
fn pg_kernel_store_load_timeline_uses_repeatable_read_snapshot() {
    let tx_client = Arc::new(ScriptedTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        tx_client.clone(),
    );
    let corr_id = Uuid::new_v4();
    let ts = DateTime::from_timestamp_millis(1_796_850_000_000).unwrap();
    let start_payload = SubEventPayload::LifecycleStarted {
        title: "Snapshot consistency check".into(),
        base_revision: None,
        initial_queue: Some("codex:implement".into()),
        metadata: BTreeMap::new(),
    };

    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_head_row(
        corr_id, 1, 1, ts,
    )]))); // load_head_tx
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_sub_event_row(
        FixtureSubEvent {
            corr_id,
            seq: 1,
            sub_event_id: Uuid::new_v4(),
            node_name: "start",
            actor_id: "operator",
            idempotency_key: "start-1",
            payload: &start_payload,
            ts,
        },
    )]))); // sub_events

    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.correlation_id, corr_id);
    assert_eq!(events.len(), 1);
    assert_eq!(
        *tx_client.modes.lock().unwrap(),
        vec![TransactionMode::RepeatableRead],
        "LoadTimeline must execute under TransactionMode::RepeatableRead to avoid head/event snapshot skew"
    );
}

#[test]
fn pg_kernel_store_rejects_blank_usage_model_before_any_sql_write() {
    let tx_client = Arc::new(ScriptedTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        tx_client.clone(),
    );
    let corr_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let t0 = 1_796_850_000_000i64;
    let ts = DateTime::from_timestamp_millis(t0).unwrap();
    let exp = DateTime::from_timestamp_millis(t0 + 60_000).unwrap();

    // Only set_config, load_head FOR UPDATE, and idempotency check are scripted — zero writes!
    for (idx, action) in [
        TransitionAction::CompleteSucceeded {
            lease_token: Some(lease_token),
            final_stage: "implement".into(),
            result_revision: None,
            summary: "done".into(),
            usage: Some(UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                latency_ms: 100,
                model: "".into(),
            }),
        },
        TransitionAction::CompleteFailed {
            lease_token: Some(lease_token),
            final_stage: "implement".into(),
            error_code: "gate_failed".into(),
            detail: "failed".into(),
            usage: Some(UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                latency_ms: 100,
                model: "   ".into(),
            }),
        },
    ]
    .into_iter()
    .enumerate()
    {
        tx_client.push(Ok(StatementResult::Affected(1))); // set_config
        tx_client.push(Ok(StatementResult::Rows(vec![fixture_leased_head_row(
            corr_id,
            2,
            2,
            "worker-1",
            lease_token,
            exp,
            ts,
        )])));
        tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // idempotency check

        let res = store.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 2,
            expected_last_seq: 2,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: format!("terminal_{idx}"),
                actor_id: "worker-1".into(),
                idempotency_key: format!("term-{idx}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action,
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 1_000,
        });
        assert!(
            matches!(res, Err(KernelError::Validation(_))),
            "terminal branch {idx} with blank usage.model must reject before SQL write, got {res:?}"
        );
    }

    assert_eq!(*tx_client.committed.lock().unwrap(), 0);
    assert_eq!(*tx_client.rolled_back.lock().unwrap(), 2);
    assert!(
        !tx_client
            .executed_sql
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("UPDATE ") || s.contains("INSERT ")),
        "no UPDATE or INSERT statement may run when UsageMetrics.model is blank"
    );
}

#[test]
fn confirm_finding1_pg_kernel_store_rejects_unentitled_or_mismatched_artifact_reference_before_write(
) {
    let tx_client = Arc::new(ScriptedTx::new());
    let external_store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::External,
        tx_client.clone(),
    );
    let secret_sha = "a".repeat(64);
    let decoy_blob = ArtifactBlob::from_bytes("text/plain", b"decoy bytes".to_vec()).unwrap();
    let t0 = 1_796_860_000_000i64;
    let ts = DateTime::from_timestamp_millis(t0).unwrap();

    // Case 1: Start referencing secret_sha without bytes -> entitlement query returns empty ->
    // rejected as Unauthorized BEFORE any INSERT into orchestrations or sub_events.
    let start_corr = Uuid::new_v4();
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // load_head FOR UPDATE -> empty
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // artifact entitlement check -> empty
    let start_res = external_store.execute(KernelStoreRequest::Start {
        command: StartOrchestrationCommand {
            correlation_id: start_corr,
            parent_correlation_id: None,
            sub_event_id: Uuid::new_v4(),
            owner_id: "mission-control".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: LifecycleKind::CodingTask,
            visibility_boundary: VisibilityBoundary::External,
            initial_stage: "implement".into(),
            initial_queue: Some("coding.muse".into()),
            policy_digest: None,
            overview: json!({"finding": 1}),
            node_name: "coding.started".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "f1-start-unentitled".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(secret_sha.clone()),
            title: "Unentitled artifact start".into(),
            base_revision: None,
            metadata: BTreeMap::new(),
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0,
    });
    assert!(
        matches!(start_res, Err(KernelError::Unauthorized(_))),
        "Start referencing unentitled artifact digest must fail with Unauthorized, got {start_res:?}"
    );
    assert_eq!(*tx_client.committed.lock().unwrap(), 0);
    assert_eq!(*tx_client.rolled_back.lock().unwrap(), 1);
    {
        let sqls = tx_client.executed_sql.lock().unwrap();
        assert!(
            sqls.iter()
                .any(|s| s.contains("FROM forge_kernel.artifacts")
                    && s.contains("forge_kernel.sub_events")
                    && s.contains("visibility_boundary")),
            "Start must verify artifact read entitlement under caller boundary; saw: {sqls:?}"
        );
        assert!(
            !sqls.iter().any(|s| s.contains("INSERT INTO ")),
            "no INSERT may run when artifact reference is unauthorized; saw: {sqls:?}"
        );
    }

    // Case 2: Transition referencing secret_sha without bytes -> entitlement query returns empty ->
    // rejected as Unauthorized BEFORE any UPDATE or INSERT.
    tx_client.executed_sql.lock().unwrap().clear();
    let tx_corr = Uuid::new_v4();
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_head_row(
        tx_corr, 1, 1, ts,
    )]))); // load_head FOR UPDATE
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // idempotency check -> empty
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // artifact entitlement check -> empty
    let tx_res = external_store.execute(KernelStoreRequest::Transition {
        correlation_id: tx_corr,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "coding.blocked".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "f1-tx-unentitled".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(secret_sha.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "unentitled ref".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 1_000,
    });
    assert!(
        matches!(tx_res, Err(KernelError::Unauthorized(_))),
        "Transition referencing unentitled artifact digest must fail with Unauthorized, got {tx_res:?}"
    );
    assert_eq!(*tx_client.committed.lock().unwrap(), 0);
    assert_eq!(*tx_client.rolled_back.lock().unwrap(), 2);
    {
        let sqls = tx_client.executed_sql.lock().unwrap();
        assert!(
            !sqls
                .iter()
                .any(|s| s.contains("UPDATE ") || s.contains("INSERT ")),
            "no UPDATE/INSERT may run on unauthorized artifact ref; saw: {sqls:?}"
        );
    }

    // Case 3: Decoy blob supplied whose sha256 != command.artifact_sha256 -> Validation before SQL!
    tx_client.executed_sql.lock().unwrap().clear();
    let decoy_res = external_store.execute(KernelStoreRequest::Transition {
        correlation_id: tx_corr,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "coding.decoy".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "f1-tx-decoy".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(secret_sha.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "decoy ref".into(),
            },
        },
        artifact: Some(decoy_blob.clone()),
        wakeup: None,
        now_unix_ms: t0 + 2_000,
    });
    assert!(
        matches!(decoy_res, Err(KernelError::Validation(_))),
        "mismatched decoy artifact blob must reject as Validation before SQL, got {decoy_res:?}"
    );
    assert!(
        tx_client.executed_sql.lock().unwrap().is_empty(),
        "mismatched decoy blob must be rejected before opening a transaction"
    );

    // Case 4: Entitled reference without bytes (entitlement query returns 1 row) succeeds!
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config
    tx_client.push(Ok(StatementResult::Rows(vec![fixture_head_row(
        tx_corr, 1, 1, ts,
    )]))); // load_head
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // idempotency check
    tx_client.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("entitled", Type::INT4, &1i32),
    ])]))); // artifact entitlement check -> entitled
    tx_client.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx_client.push(Ok(StatementResult::Affected(1))); // INSERT sub_events
    let ok_res = external_store.execute(KernelStoreRequest::Transition {
        correlation_id: tx_corr,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "coding.entitled".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "f1-tx-entitled".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(decoy_blob.sha256.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "entitled ref".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 3_000,
    });
    assert!(
        matches!(ok_res, Ok(KernelStoreResponse::Committed(_))),
        "entitled artifact reference without bytes must commit, got {ok_res:?}"
    );
    assert_eq!(*tx_client.committed.lock().unwrap(), 1);
}

#[test]
fn pg_kernel_store_principal_enforcement_denies_unenrolled_drive_packet_and_admits_enrolled() {
    let tx_client = Arc::new(ScriptedTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::External,
        tx_client.clone(),
    )
    .with_principal_enforcement(true);

    let start_cmd = StartOrchestrationCommand {
        correlation_id: Uuid::new_v4(),
        parent_correlation_id: None,
        sub_event_id: Uuid::new_v4(),
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        lifecycle_kind: LifecycleKind::ReleasePromotion,
        visibility_boundary: VisibilityBoundary::External,
        initial_stage: "drive.candidate_test".into(),
        initial_queue: Some("mac-drive-ingest".into()),
        policy_digest: None,
        overview: json!({"packet_kind": "candidate_test"}),
        node_name: "drive.packet_notified".into(),
        actor_id: "mcp.drive_packet".into(),
        idempotency_key: "enroll-check-1".into(),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        title: "Enroll admission proof".into(),
        base_revision: None,
        metadata: BTreeMap::new(),
    };

    // 1. Before enrollment (0 rows in principals/capability_grants): fails with Unauthorized (403).
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config RLS
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // principals JOIN capability_grants -> empty
    let denied = store.execute(KernelStoreRequest::Start {
        command: start_cmd.clone(),
        artifact: None,
        wakeup: None,
        now_unix_ms: 1_796_950_000_000,
    });
    assert!(
        matches!(denied, Err(KernelError::Unauthorized(_))),
        "expected Unauthorized when principal is not enrolled, got {denied:?}"
    );
    let denied_sqls = std::mem::take(&mut *tx_client.executed_sql.lock().unwrap());
    assert!(
        denied_sqls
            .iter()
            .any(|s| s.contains("FROM forge_kernel.principals")),
        "must query forge_kernel.principals before starting orchestration"
    );
    assert!(
        denied_sqls
            .iter()
            .all(|s| !s.contains("INSERT INTO forge_kernel.orchestrations")),
        "denied principal must never insert orchestration rows"
    );

    // 2. After enrollment (1 active grant row): commits cleanly.
    tx_client.push(Ok(StatementResult::Affected(1))); // set_config RLS
    tx_client.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("enrolled", Type::INT4, &1i32),
    ])]))); // enrolled principal + grant
    tx_client.push(Ok(StatementResult::Rows(Vec::new()))); // load_head (none)
    tx_client.push(Ok(StatementResult::Affected(1))); // INSERT orchestrations
    tx_client.push(Ok(StatementResult::Affected(1))); // INSERT sub_events
    let ok = store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: 1_796_950_001_000,
        })
        .unwrap();
    assert!(matches!(ok, KernelStoreResponse::Committed(_)));
}
