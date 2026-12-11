//! Offline scripted transaction tests verifying single-Tx dual-write commit & rollback.

use super::kernel_dual_write::{on_cancel, on_review_decide, on_submit, on_worker_publish};
use super::kernel_store::PgKernelStore;
use super::worker::{Claim, PublishReceipt};
use crate::error::AdapterError;
use crate::io_client::{
    complete_transaction, DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::decision_requests::{ReviewDecideRequest, ReviewDecision};
use forge_work::kernel::{
    build_coding_claim_spec, build_coding_start, CodingStartSpec, KernelError, KernelStoreRequest,
    KernelStoreResponse, SubEventPayload, VisibilityBoundary,
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::parse_work_config;
use forge_work::work_requests::{CancelRequest, SubmitRequest};
use serde_json::json;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

pub(super) struct ScriptedDualTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    pub(super) sqls: Mutex<Vec<String>>,
    param_debug: Mutex<Vec<Vec<String>>>,
    committed: Mutex<usize>,
    rolled_back: Mutex<usize>,
}

impl ScriptedDualTx {
    pub(super) fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            param_debug: Mutex::new(Vec::new()),
            committed: Mutex::new(0),
            rolled_back: Mutex::new(0),
        }
    }

    pub(super) fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }
}

pub(super) struct Handle<'a>(pub(super) &'a ScriptedDualTx);

impl StatementClient for Handle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.0.sqls.lock().unwrap().push(stmt.sql.to_string());
        self.0
            .param_debug
            .lock()
            .unwrap()
            .push(stmt.parameters.iter().map(|p| format!("{p:?}")).collect());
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

pub(super) fn head_row(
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
            tx.execute_count(
                "UPDATE forge_agent.coding_attempts SET phase='running'",
                &[],
            )?;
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

pub(super) fn sub_event_row(
    corr_id: Uuid,
    seq: i64,
    sub_event_id: Uuid,
    idempotency_key: &str,
    payload: &SubEventPayload,
    ts: DateTime<Utc>,
) -> DatabaseRow {
    let role = "stage".to_string();
    let kind = payload.node_kind().to_string();
    let node_name = "coding.event".to_string();
    let actor_id = "worker-1".to_string();
    let idem = idempotency_key.to_string();
    let causation: Vec<Uuid> = Vec::new();
    let art: Option<String> = None;
    let payload_json = payload.to_json_value();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &corr_id),
        FixtureColumn::new("seq", Type::INT8, &seq),
        FixtureColumn::new("sub_event_id", Type::UUID, &sub_event_id),
        FixtureColumn::new("node_role", Type::TEXT, &role),
        FixtureColumn::new("node_kind", Type::TEXT, &kind),
        FixtureColumn::new("node_name", Type::TEXT, &node_name),
        FixtureColumn::new("actor_id", Type::TEXT, &actor_id),
        FixtureColumn::new("idempotency_key", Type::TEXT, &idem),
        FixtureColumn::new("causation_ids", Type::UUID_ARRAY, &causation),
        FixtureColumn::new("artifact_sha256", Type::TEXT, &art),
        FixtureColumn::new("payload", Type::JSONB, &payload_json),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
    ])
}

pub(super) fn sample_claim(
    task_id: Uuid,
    attempt_id: Uuid,
    attempt_token: Uuid,
    deadline_at: String,
) -> Claim {
    Claim {
        task_id: task_id.to_string(),
        project_alias: "homelab".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        recipe: json!({"version": 2, "backend": "codex", "mode": "implement"}),
        attempt_id,
        attempt_token,
        worker_id: "worker-1".into(),
        incarnation: Uuid::new_v4(),
        lease_expires_at: deadline_at.clone(),
        deadline_at,
        unit_name: "unit-1".into(),
        task_kind: "feature".into(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: None,
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    }
}

#[test]
fn finding1_on_submit_inserts_m83_frozen_policy_columns_and_rejects_conflicting_body() {
    let client = Arc::new(ScriptedDualTx::new());
    let store = PgWorkStore::new(
        client.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_kernel_dual_write(true);
    let digest = "b".repeat(64);
    let snapshot = json!({"policy_digest": digest, "version": 1, "rules": {"a": 1}});
    let conflicting_spec = json!({"policy_digest": digest, "version": 2, "rules": {"a": 99}});
    let policy_kind = "workflow_snapshot".to_string();
    let req = SubmitRequest {
        workflow_policy_id: None,
        delivery_admission: None,
        project_alias: "homelab".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        recipe_digest: "a".repeat(64),
        prompt: "Managed task".into(),
        acceptance_criteria: "Tests pass".into(),
        idempotency_key: "submit-f1".into(),
        auto_repair: true,
        workflow_policy_digest: Some(digest.clone()),
        workflow_snapshot: Some(snapshot.clone()),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
        task_kind: "feature".into(),
        defect: None,
    };

    // Script conflict: INSERT ON CONFLICT DO NOTHING -> Affected(0), then SELECT returns conflicting spec.
    client.push(Ok(StatementResult::Affected(0)));
    client.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("policy_kind", Type::TEXT, &policy_kind),
        FixtureColumn::new("spec", Type::JSONB, &conflicting_spec),
    ])])));

    let mut h = Handle(&client);
    let mut tx = Tx::new(&mut h);
    let result = on_submit(
        &mut tx,
        &store,
        &req,
        Uuid::new_v4(),
        "Managed task",
        &None,
        Some(&snapshot),
        false,
        Uuid::new_v4(),
    );
    let sqls = client.sqls.lock().unwrap();
    assert!(
        sqls[0].contains("policy_kind")
            && sqls[0].contains("spec")
            && !sqls[0].contains("schema_version")
            && !sqls[0].contains("policy_body"),
        "frozen_policies insert must use M83 columns (policy_digest, policy_kind, spec), got: {}",
        sqls[0]
    );
    assert!(
        result.is_err(),
        "conflicting frozen policy content at existing digest must be rejected in-transaction"
    );
}

#[test]
fn finding2_pg_kernel_store_scopes_outbox_and_artifact_sql_and_0085_enables_artifact_rls() {
    let client = Arc::new(ScriptedDualTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::External,
        client.clone(),
    );
    let ts = Utc::now().timestamp_millis();

    // LoadArtifact must join/check sub_events + orchestrations boundary.
    client.push(Ok(StatementResult::Affected(1))); // set_config
    client.push(Ok(StatementResult::Rows(vec![])));
    store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: "a".repeat(64),
        })
        .unwrap();

    // ReserveOutbox, ConfirmOutbox, PruneOutbox must scope to visible orchestrations boundary.
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Rows(vec![])));
    store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: Uuid::new_v4(),
            limit: 4,
            lease_ttl_secs: 30,
            now_unix_ms: ts,
        })
        .unwrap();

    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Affected(0)));
    store
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: Uuid::new_v4(),
            outbox_seqs: vec![1],
            now_unix_ms: ts,
        })
        .unwrap();

    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Affected(0)));
    store
        .execute(KernelStoreRequest::PruneOutbox { limit: 4 })
        .unwrap();

    let sqls = client.sqls.lock().unwrap();
    assert!(
        sqls[1].contains("forge_kernel.sub_events")
            && sqls[1].contains("forge_kernel.orchestrations")
            && sqls[1].contains("visibility_boundary"),
        "LoadArtifact SQL must scope to visible orchestration boundary, got: {}",
        sqls[1]
    );
    for (label, idx) in [
        ("ReserveOutbox", 3),
        ("ConfirmOutbox", 5),
        ("PruneOutbox", 7),
    ] {
        assert!(
            sqls[idx].contains("forge_kernel.orchestrations")
                && sqls[idx].contains("visibility_boundary"),
            "{label} SQL must enforce orchestration visibility_boundary predicate, got: {}",
            sqls[idx]
        );
    }

    // Migration 0085 must exist, be wired into apply.sql after 0084, enable artifact RLS, and be verified.
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let sql_dir = repo_root.join("src/resources/deploy/mission-control/sql");
    let apply_sql = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let mig_85 = std::fs::read_to_string(
        sql_dir.join("migrations/0085_fsm_kernel_artifact_boundary_rls.sql"),
    )
    .expect("migration 0085 must exist");
    let verify_sql =
        std::fs::read_to_string(sql_dir.join("management/verify-fsm-event-kernel.sql")).unwrap();
    assert!(apply_sql.contains("migrations/0085_fsm_kernel_artifact_boundary_rls.sql"));
    assert!(mig_85.contains("ALTER TABLE forge_kernel.artifacts ENABLE ROW LEVEL SECURITY"));
    assert!(mig_85.contains("artifacts_boundary_select"));
    assert!(verify_sql.contains("version = 85"));
}

#[test]
fn finding3_lazy_seeding_preserves_external_visibility_for_pre_slice2_external_task() {
    let client = Arc::new(ScriptedDualTx::new());
    let cfg = parse_work_config(&json!({
        "owner": "leo",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex", "model": "gpt-5",
                "resource_profile": "forge-coding-v10", "branch": "feature/codex"
            },
            "muse-db-primary": {
                "backend": "muse", "model": "external-runner",
                "resource_profile": "forge-external-db-v2", "branch": "feature/muse",
                "execution_enabled": true
            }
        }
    }))
    .unwrap();
    let store = PgWorkStore::new(
        client.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&cfg)
    .unwrap()
    .with_kernel_dual_write(true);

    let task_id = Uuid::new_v4();
    let ts = Utc::now();
    // 1. ensure_coding_head_tx -> load_head_in_tx (set_config + SELECT -> empty) + pinned_recipe lookup (empty)
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Rows(vec![])));
    client.push(Ok(StatementResult::Rows(vec![])));
    // 2. Start seeded head (set_config + load_head -> empty + INSERT orchestrations + INSERT sub_events)
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Rows(vec![])));
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Affected(1)));
    // 3. Cancel transition (set_config + load_head -> seeded row + idempotency -> empty + UPDATE + INSERT sub_events)
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Rows(vec![head_row(
        task_id,
        "queued",
        Some("coding.muse-db-primary"),
        None,
        None,
        ts,
    )])));
    client.push(Ok(StatementResult::Rows(vec![])));
    client.push(Ok(StatementResult::Affected(1)));
    client.push(Ok(StatementResult::Affected(1)));

    let req = CancelRequest {
        project_alias: "homelab".into(),
        task_id,
        expected_revision: 1,
        idempotency_key: "cancel-ext-1".into(),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
        cause: None,
    };
    let mut h = Handle(&client);
    let mut tx = Tx::new(&mut h);
    on_cancel(
        &mut tx,
        &store,
        &req,
        "plan",
        "muse-db-primary",
        "operator_request",
        Uuid::new_v4(),
    )
    .unwrap();

    let sqls = client.sqls.lock().unwrap();
    let params = client.param_debug.lock().unwrap();
    let insert_idx = sqls
        .iter()
        .position(|s| s.contains("INSERT INTO forge_kernel.orchestrations"))
        .expect("seeded orchestration insert");
    assert!(
        params[insert_idx].iter().any(|p| p.contains("external")),
        "lazy-seeded external task must bind visibility_boundary='external', params={:?}",
        params[insert_idx]
    );

    // Also verify on_review_decide with request.agent_profile = None preserves external visibility
    // using the task's actual agent_profile rather than defaulting to internal "codex".
    let client2 = Arc::new(ScriptedDualTx::new());
    let store2 = PgWorkStore::new(
        client2.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&cfg)
    .unwrap()
    .with_kernel_dual_write(true);
    let task2 = Uuid::new_v4();
    // 1. ensure_coding_head_tx -> load_head_in_tx (set_config + SELECT -> empty) + pinned_recipe lookup (empty)
    client2.push(Ok(StatementResult::Affected(1)));
    client2.push(Ok(StatementResult::Rows(vec![])));
    client2.push(Ok(StatementResult::Rows(vec![])));
    // 2. Start seeded head (set_config + load_head -> empty + INSERT orchestrations + INSERT sub_events)
    client2.push(Ok(StatementResult::Affected(1)));
    client2.push(Ok(StatementResult::Rows(vec![])));
    client2.push(Ok(StatementResult::Affected(1)));
    client2.push(Ok(StatementResult::Affected(1)));
    // 3. Cancel review decision transition (set_config + load_head -> seeded + idem -> empty + UPDATE + INSERT)
    client2.push(Ok(StatementResult::Affected(1)));
    client2.push(Ok(StatementResult::Rows(vec![head_row(
        task2,
        "queued",
        Some("coding.muse-db-primary"),
        None,
        None,
        ts,
    )])));
    client2.push(Ok(StatementResult::Rows(vec![])));
    client2.push(Ok(StatementResult::Affected(1)));
    client2.push(Ok(StatementResult::Affected(1)));

    let decide_req = ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: task2,
        expected_revision: 1,
        review_id: Uuid::new_v4(),
        decision: ReviewDecision::Cancel,
        agent_profile: None,
        note: "Cancel external task".into(),
        idempotency_key: "decide-cancel-ext-1".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: None,
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
    };
    {
        let mut h2 = Handle(&client2);
        let mut tx2 = Tx::new(&mut h2);
        on_review_decide(
            &mut tx2,
            &store2,
            &decide_req,
            "plan",
            "muse-db-primary",
            Uuid::new_v4(),
            None,
            None,
        )
        .unwrap();
    }
    let sqls2 = client2.sqls.lock().unwrap();
    let params2 = client2.param_debug.lock().unwrap();
    let insert_idx2 = sqls2
        .iter()
        .position(|s| s.contains("INSERT INTO forge_kernel.orchestrations"))
        .expect("seeded external orchestration insert on review_decide");
    assert!(
        params2[insert_idx2].iter().any(|p| p.contains("external")),
        "on_review_decide lazy seeding with agent_profile=None must preserve external visibility, params={:?}",
        params2[insert_idx2]
    );
}

#[test]
fn finding4_retried_worker_publish_resolves_replay_without_requeueing_blocked_head() {
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let ts = Utc::now();
    let deadline = (ts + chrono::Duration::seconds(300)).to_rfc3339();
    let claim = sample_claim(task_id, attempt_id, attempt_token, deadline);
    let receipt = PublishReceipt {
        task_id,
        project_alias: "homelab".into(),
        attempt_id,
        outcome: "completed".into(),
        outcome_digest: "d".repeat(64),
        revision: 2,
        status: "awaiting_review".into(),
        result: None,
    };
    let publish_ev = SubEventPayload::StageBlocked {
        stage: "implement".into(),
        blocker_code: "awaiting_review".into(),
        detail: "ready for review".into(),
    };
    let claim_ev = SubEventPayload::StageLeased {
        stage: "implement".into(),
        queue: "coding.codex".into(),
        holder: "worker-1".into(),
        lease_token: attempt_token,
        lease_ttl_secs: 60,
    };
    let publish_idem = format!("publish:{attempt_id}");
    let claim_idem = format!("claim:{attempt_id}");

    struct RoutingPublishClient {
        task_id: Uuid,
        attempt_id: Uuid,
        ts: DateTime<Utc>,
        publish_idem: String,
        claim_idem: String,
        publish_ev: SubEventPayload,
        claim_ev: SubEventPayload,
        sqls: Vec<String>,
        requeued: bool,
    }

    impl StatementClient for RoutingPublishClient {
        fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
            let sql = stmt.sql.to_string();
            let params_dbg: Vec<String> =
                stmt.parameters.iter().map(|p| format!("{p:?}")).collect();
            self.sqls.push(sql.clone());
            if sql.contains("set_config") {
                return Ok(StatementResult::Affected(1));
            }
            if sql.contains("FROM forge_kernel.orchestrations") {
                let status = if self.requeued { "queued" } else { "blocked" };
                let queue = if self.requeued {
                    Some("coding.codex")
                } else {
                    None
                };
                return Ok(StatementResult::Rows(vec![head_row(
                    self.task_id,
                    status,
                    queue,
                    None,
                    None,
                    self.ts,
                )]));
            }
            if sql.contains("FROM forge_kernel.sub_events") {
                if params_dbg.iter().any(|p| p.contains(&self.publish_idem)) {
                    return Ok(StatementResult::Rows(vec![sub_event_row(
                        self.task_id,
                        3,
                        Uuid::new_v4(),
                        &self.publish_idem,
                        &self.publish_ev,
                        self.ts,
                    )]));
                }
                if params_dbg.iter().any(|p| p.contains(&self.claim_idem)) {
                    return Ok(StatementResult::Rows(vec![sub_event_row(
                        self.task_id,
                        2,
                        self.attempt_id,
                        &self.claim_idem,
                        &self.claim_ev,
                        self.ts,
                    )]));
                }
                return Ok(StatementResult::Rows(vec![]));
            }
            if sql.contains("UPDATE forge_kernel.orchestrations") {
                self.requeued = true;
                return Ok(StatementResult::Affected(1));
            }
            Ok(StatementResult::Affected(1))
        }
    }

    let mut client = RoutingPublishClient {
        task_id,
        attempt_id,
        ts,
        publish_idem,
        claim_idem,
        publish_ev,
        claim_ev,
        sqls: Vec::new(),
        requeued: false,
    };
    {
        let mut tx = Tx::new(&mut client);
        on_worker_publish(
            &mut tx,
            true,
            "leo",
            &claim,
            &receipt,
            None,
            None,
            "ready for review",
            None,
            None,
        )
        .unwrap();
    }
    assert!(
        !client.requeued
            && !client
                .sqls
                .iter()
                .any(|s| s.contains("UPDATE forge_kernel.orchestrations")),
        "retried publish must resolve replay before any requeue/claim mutation, ran SQL: {:?}",
        client.sqls
    );
}
