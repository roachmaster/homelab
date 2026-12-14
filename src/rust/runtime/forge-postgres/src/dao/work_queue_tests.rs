//! Scripted-transaction unit tests for `PgWorkQueueStore` proving exact SQL bindings,
//! RLS GUC scoping, aging SQL, `FOR UPDATE OF wi SKIP LOCKED`, `touched_files &&` auto-dependencies,
//! stage-fact gating, atomic terminal closure, and non-mutating `authorization_gate` opens.

use super::work_queue::{PgWorkQueueStore, CLAIM_NEXT_WORK_ITEM_SQL};
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    empty_metadata, AdvanceStageInput, BacklogEnqueueInput, BlockKind, ClaimWorkInput,
    ClaimWorkspaceOrderBindingInput, IntakeKind, OpenBlockDecisionInput, PacketSettleIntakeInput,
    PacketSliceSpec, StageFact, TerminalOutcome, TerminalSettleInput, WorkItemKind, WorkQueueError,
    WorkQueueRequest, WorkQueueResponse, WorkState,
};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
    commits: Mutex<Vec<bool>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            commits: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }

    fn recorded_sqls(&self) -> Vec<String> {
        self.sqls.lock().unwrap().clone()
    }
}

struct Handle<'a>(&'a ScriptedTx);

impl StatementClient for Handle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.0.sqls.lock().unwrap().push(stmt.sql.to_owned());
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected SQL in ScriptedTx: {}", stmt.sql))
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
        let result = body(&mut tx);
        self.commits.lock().unwrap().push(result.is_ok());
        result
    }
}

#[allow(clippy::too_many_arguments)]
fn fixture_work_item_row(
    work_item_id: Uuid,
    work_state: &str,
    terminal_outcome: Option<&str>,
    candidate_tree_sha: Option<&str>,
    base_rank: i32,
    enqueued_at_claim_seq: i64,
    claimed_by: Option<&str>,
    lease_token: Option<Uuid>,
    touched_files: Vec<String>,
    version: i64,
    ts: DateTime<Utc>,
    settled_at: Option<DateTime<Utc>>,
) -> DatabaseRow {
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let corr: Option<Uuid> = None;
    let parent: Option<Uuid> = None;
    let work_key: Option<String> = None;
    let work_kind = "feature".to_owned();
    let title = "Queue item".to_owned();
    let state = work_state.to_owned();
    let outcome = terminal_outcome.map(str::to_owned);
    let tree = candidate_tree_sha.map(str::to_owned);
    let commit: Option<String> = None;
    let owner_agent: Option<String> = None;
    let policy_digest: Option<String> = None;
    let req_cap = "coding.task.execute".to_owned();
    let claimed_by_s = claimed_by.map(str::to_owned);
    let claimed_at = claimed_by.map(|_| ts);
    let lease_exp = lease_token.map(|_| ts);
    let intake = Some("work.backlog.enqueue@1".to_owned());
    let idem: Option<String> = None;
    let metadata = Value::Object(serde_json::Map::new());

    DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &work_item_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("correlation_id", Type::UUID, &corr),
        FixtureColumn::new("parent_work_item_id", Type::UUID, &parent),
        FixtureColumn::new("work_key", Type::TEXT, &work_key),
        FixtureColumn::new("work_kind", Type::TEXT, &work_kind),
        FixtureColumn::new("title", Type::TEXT, &title),
        FixtureColumn::new("work_state", Type::TEXT, &state),
        FixtureColumn::new("terminal_outcome", Type::TEXT, &outcome),
        FixtureColumn::new("candidate_tree_sha", Type::TEXT, &tree),
        FixtureColumn::new("candidate_commit_oid", Type::TEXT, &commit),
        FixtureColumn::new("owner_agent", Type::TEXT, &owner_agent),
        FixtureColumn::new("policy_digest", Type::TEXT, &policy_digest),
        FixtureColumn::new("base_rank", Type::INT4, &base_rank),
        FixtureColumn::new("enqueued_at_claim_seq", Type::INT8, &enqueued_at_claim_seq),
        FixtureColumn::new("required_capability", Type::TEXT, &req_cap),
        FixtureColumn::new("claimed_by", Type::TEXT, &claimed_by_s),
        FixtureColumn::new("claimed_at", Type::TIMESTAMPTZ, &claimed_at),
        FixtureColumn::new("lease_token", Type::UUID, &lease_token),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &lease_exp),
        FixtureColumn::new("touched_files", Type::TEXT_ARRAY, &touched_files),
        FixtureColumn::new("intake_kind", Type::TEXT, &intake),
        FixtureColumn::new("idempotency_key", Type::TEXT, &idem),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("state_entered_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("settled_at", Type::TIMESTAMPTZ, &settled_at),
        FixtureColumn::new("metadata", Type::JSONB, &metadata),
    ])
}

#[test]
fn pg_work_queue_claim_uses_pure_sql_aging_and_skip_locked_and_increments_claim_seq() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let item_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. upsert project_claim_sequences
    scripted.push(Ok(StatementResult::Affected(0)));
    // 3. read current claim_seq = 6
    let seq_before: i64 = 6;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_before),
    ])])));
    // 4. CLAIM_NEXT_WORK_ITEM_SQL returns item_id with dynamic_rank = 8 (base 10 - 6/3)
    let ver: i64 = 1;
    let dyn_rank: i64 = 8;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("version", Type::INT8, &ver),
        FixtureColumn::new("dynamic_rank", Type::INT8, &dyn_rank),
    ])])));
    // 5. UPDATE work_items -> in_progress
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        10,
        0,
        Some("forge_coding_worker:agy"),
        Some(lease_token),
        vec![],
        2,
        ts,
        None,
    )])));
    // 6. UPDATE project_claim_sequences -> 7
    let seq_after: i64 = 7;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_after),
    ])])));

    let resp = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token,
            lease_ttl_secs: 600,
            now_unix_ms: 1_797_000_000_000,
            workspace_binding: None,
        }))
        .unwrap();

    let WorkQueueResponse::Claimed(Some(claimed)) = resp else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed.item.work_item_id, item_id);
    assert_eq!(claimed.item.work_state, WorkState::InProgress);
    assert_eq!(claimed.dynamic_rank, 8);
    assert_eq!((claimed.claim_seq_before, claimed.claim_seq_after), (6, 7));
    assert_eq!(claimed.workspace_binding, None);

    let sqls = scripted.recorded_sqls();
    assert!(sqls[0].contains("set_config('forge.kernel_owner'"));
    assert_eq!(sqls[3], CLAIM_NEXT_WORK_ITEM_SQL);
    assert!(sqls[3].contains("GREATEST(0::bigint, $3::bigint - wi.enqueued_at_claim_seq) / 3"));
    assert!(sqls[3].contains("FOR UPDATE OF wi SKIP LOCKED"));
    assert!(sqls[3].contains("forge_kernel.capability_grants"));
    assert!(sqls[3].contains("forge_kernel.work_dependency_satisfaction_v"));
    assert!(sqls[3].contains("forge_kernel.transition_block_decisions"));
    assert!(sqls[5].contains("SET claim_seq = claim_seq + 1"));
}

#[test]
fn pg_work_queue_enqueue_stamps_claim_seq_and_inserts_touched_files_merged_dependencies() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let new_id = Uuid::new_v4();
    let upstream_id = Uuid::new_v4();

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. upsert project_claim_sequences
    scripted.push(Ok(StatementResult::Affected(0)));
    // 3. read claim_seq = 4
    let claim_seq: i64 = 4;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &claim_seq),
    ])])));
    // 4. INSERT work_items
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        new_id,
        "queued",
        None,
        None,
        50,
        4,
        None,
        None,
        vec!["src/lib.rs".into()],
        1,
        ts,
        None,
    )])));
    // 5. INSERT work_dependencies via touched_files &&
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("depends_on_work_item_id", Type::UUID, &upstream_id),
    ])])));

    let resp = store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: Some(new_id),
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: None,
            work_kind: WorkItemKind::Feature,
            title: "Touch lib".into(),
            base_rank: 50,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["./src/lib.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: None,
            metadata: empty_metadata(),
            now_unix_ms: 1_797_000_000_000,
        }))
        .unwrap();

    let WorkQueueResponse::Enqueued(enq) = resp else {
        panic!("expected Enqueued");
    };
    assert_eq!(enq.item.enqueued_at_claim_seq, 4);
    assert_eq!(enq.item.intake_kind, Some(IntakeKind::WorkBacklogEnqueue));
    assert_eq!(enq.auto_dependency_ids, vec![upstream_id]);

    let sqls = scripted.recorded_sqls();
    assert!(sqls[4].contains("INSERT INTO forge_kernel.work_dependencies"));
    assert!(sqls[4].contains("'merged'"));
    assert!(sqls[4].contains("existing.touched_files && $5"));
}

#[test]
fn pg_work_queue_advance_stage_rejects_missing_stage_fact_and_rolls_back() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let item_id = Uuid::new_v4();
    let tree = "a".repeat(40);

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. SELECT work_items FOR UPDATE (currently stage1_verify)
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "stage1_verify",
        None,
        Some(&tree),
        10,
        0,
        Some("forge_coding_worker:agy"),
        None,
        vec![],
        3,
        ts,
        None,
    )])));
    // 3. open block check -> none
    scripted.push(Ok(StatementResult::Rows(vec![])));
    // 4. stage_facts check for 'merged' -> empty (missing!)
    scripted.push(Ok(StatementResult::Rows(vec![])));

    let err = store
        .execute(WorkQueueRequest::AdvanceStage(AdvanceStageInput {
            work_item_id: item_id,
            expected_version: 3,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 1_797_000_000_000,
        }))
        .unwrap_err();
    assert_eq!(
        err,
        WorkQueueError::MissingStageFact {
            work_item_id: item_id,
            target_state: WorkState::Stage2Main,
            missing_fact: StageFact::Merged,
        }
    );
    assert_eq!(*scripted.commits.lock().unwrap(), vec![false]);
}

#[test]
fn pg_work_queue_terminal_settle_writes_outcome_and_settled_at_atomically() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let item_id = Uuid::new_v4();

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. load work_item FOR UPDATE (queued)
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "queued",
        None,
        None,
        10,
        0,
        None,
        None,
        vec![],
        1,
        ts,
        None,
    )])));
    // 3. atomic UPDATE setting work_state='done', terminal_outcome='cancelled', settled_at
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "done",
        Some("cancelled"),
        None,
        10,
        0,
        None,
        None,
        vec![],
        2,
        ts,
        Some(ts),
    )])));

    let resp = store
        .execute(WorkQueueRequest::SettleTerminal(TerminalSettleInput {
            work_item_id: item_id,
            expected_version: 1,
            outcome: TerminalOutcome::Cancelled,
            now_unix_ms: 1_797_000_000_000,
        }))
        .unwrap();
    let WorkQueueResponse::Settled(done) = resp else {
        panic!("expected Settled");
    };
    assert_eq!(done.work_state, WorkState::Done);
    assert_eq!(done.terminal_outcome, Some(TerminalOutcome::Cancelled));
    assert_eq!(done.settled_at_ms, Some(ts.timestamp_millis()));

    let sqls = scripted.recorded_sqls();
    assert!(sqls[2].contains("SET work_state = 'done', terminal_outcome = $3, settled_at = $4"));
}

#[test]
fn pg_work_queue_open_authorization_gate_never_updates_work_items() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let item_id = Uuid::new_v4();
    let decision_id = Uuid::new_v4();

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. SELECT work_items (stage3_rc)
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "stage3_rc",
        None,
        Some(&"a".repeat(40)),
        10,
        0,
        Some("forge_coding_worker:agy"),
        None,
        vec![],
        5,
        ts,
        None,
    )])));
    // 3. INSERT transition_block_decisions RETURNING ...
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let corr: Option<Uuid> = None;
    let transition = "stage3_rc->stage4_qa".to_owned();
    let from_state = Some("stage3_rc".to_owned());
    let to_state = Some("stage4_qa".to_owned());
    let block_kind = "authorization_gate".to_owned();
    let rule_id = "gate.release_signoff".to_owned();
    let policy_version = "v1".to_owned();
    let evidence_ref = Some("ev://rc".to_owned());
    let resolution = Some("awaiting owner".to_owned());
    let resolved_at: Option<DateTime<Utc>> = None;
    let resolved_by: Option<String> = None;
    let metadata = empty_metadata();
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &decision_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("correlation_id", Type::UUID, &corr),
        FixtureColumn::new("transition", Type::TEXT, &transition),
        FixtureColumn::new("from_state", Type::TEXT, &from_state),
        FixtureColumn::new("to_state", Type::TEXT, &to_state),
        FixtureColumn::new("block_kind", Type::TEXT, &block_kind),
        FixtureColumn::new("rule_id", Type::TEXT, &rule_id),
        FixtureColumn::new("policy_version", Type::TEXT, &policy_version),
        FixtureColumn::new("evidence_ref", Type::TEXT, &evidence_ref),
        FixtureColumn::new("resolution", Type::TEXT, &resolution),
        FixtureColumn::new("blocked_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("resolved_at", Type::TIMESTAMPTZ, &resolved_at),
        FixtureColumn::new("resolved_by", Type::TEXT, &resolved_by),
        FixtureColumn::new("metadata", Type::JSONB, &metadata),
    ])])));

    let resp = store
        .execute(WorkQueueRequest::OpenBlockDecision(
            OpenBlockDecisionInput {
                decision_id: Some(decision_id),
                work_item_id: item_id,
                correlation_id: None,
                transition: "stage3_rc->stage4_qa".into(),
                to_state: Some(WorkState::Stage4Qa),
                block_kind: BlockKind::AuthorizationGate,
                rule_id: "gate.release_signoff".into(),
                policy_version: "v1".into(),
                evidence_ref: Some("ev://rc".into()),
                resolution: Some("awaiting owner".into()),
                metadata: empty_metadata(),
                now_unix_ms: 1_797_000_000_000,
            },
        ))
        .unwrap();

    let WorkQueueResponse::BlockOpened(dec) = resp else {
        panic!("expected BlockOpened");
    };
    assert_eq!(dec.block_kind, BlockKind::AuthorizationGate);
    assert!(dec.resolved_at_ms.is_none());
    assert_eq!(dec.from_state, Some(WorkState::Stage3Rc));

    // Prove zero UPDATE statements touched forge_kernel.work_items.
    let sqls = scripted.recorded_sqls();
    assert!(!sqls
        .iter()
        .any(|s| s.contains("UPDATE forge_kernel.work_items")));
    assert!(sqls[2].contains("INSERT INTO forge_kernel.transition_block_decisions"));
    assert!(sqls[2].contains("NULL, NULL"));
}

#[test]
fn pg_work_queue_claim_returns_none_without_incrementing_claim_seq_when_unmatched() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let seq_before: i64 = 5;

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. upsert project_claim_sequences
    scripted.push(Ok(StatementResult::Affected(0)));
    // 3. read claim_seq = 5
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_before),
    ])])));
    // 4. CLAIM_NEXT_WORK_ITEM_SQL returns 0 rows (capability mismatch / locked / blocked)
    scripted.push(Ok(StatementResult::Rows(vec![])));

    let resp = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_gpu_worker".into(),
            lease_token: Uuid::new_v4(),
            lease_ttl_secs: 300,
            now_unix_ms: 1_797_000_000_000,
            workspace_binding: None,
        }))
        .unwrap();
    assert_eq!(resp, WorkQueueResponse::Claimed(None));

    let sqls = scripted.recorded_sqls();
    assert_eq!(sqls.len(), 4);
    assert_eq!(sqls[3], CLAIM_NEXT_WORK_ITEM_SQL);
    assert!(
        !sqls
            .iter()
            .any(|s| s.contains("UPDATE forge_kernel.project_claim_sequences")),
        "unmatched claim must never advance project_claim_sequences"
    );
}

#[test]
fn pg_work_queue_packet_settle_intake_stamps_claim_seq_and_derives_overlap_edges() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let slice_1_id = Uuid::new_v4();
    let slice_2_id = Uuid::new_v4();
    let claim_seq: i64 = 9;

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. upsert project_claim_sequences
    scripted.push(Ok(StatementResult::Affected(0)));
    // 3. read claim_seq = 9
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &claim_seq),
    ])])));
    // 4. INSERT slice 1 (touched_files = [src/shared.rs])
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        slice_1_id,
        "queued",
        None,
        None,
        50,
        9,
        None,
        None,
        vec!["src/shared.rs".into()],
        1,
        ts,
        None,
    )])));
    // 5. touched_files overlap check for slice 1 -> none
    scripted.push(Ok(StatementResult::Rows(vec![])));
    // 6. INSERT slice 2 (touched_files = [src/shared.rs, src/s2.rs])
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        slice_2_id,
        "queued",
        None,
        None,
        40,
        9,
        None,
        None,
        vec!["src/s2.rs".into(), "src/shared.rs".into()],
        1,
        ts,
        None,
    )])));
    // 7. touched_files overlap check for slice 2 -> depends on slice 1 ('merged')
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("depends_on_work_item_id", Type::UUID, &slice_1_id),
    ])])));

    let resp = store
        .execute(WorkQueueRequest::IntakeSettledPacket(
            PacketSettleIntakeInput {
                project_alias: "homelab".into(),
                visibility_boundary: VisibilityBoundary::Internal,
                correlation_id: None,
                policy_digest: None,
                slices: vec![
                    PacketSliceSpec {
                        work_item_id: Some(slice_1_id),
                        work_key: Some("PKT-1".into()),
                        work_kind: WorkItemKind::Feature,
                        title: "Slice 1".into(),
                        base_rank: 50,
                        required_capability: "coding.task.execute".into(),
                        touched_files: vec!["src/shared.rs".into()],
                        explicit_dependencies: vec![],
                        idempotency_key: None,
                        metadata: empty_metadata(),
                    },
                    PacketSliceSpec {
                        work_item_id: Some(slice_2_id),
                        work_key: Some("PKT-2".into()),
                        work_kind: WorkItemKind::Feature,
                        title: "Slice 2".into(),
                        base_rank: 40,
                        required_capability: "coding.task.execute".into(),
                        touched_files: vec!["src/shared.rs".into(), "src/s2.rs".into()],
                        explicit_dependencies: vec![],
                        idempotency_key: None,
                        metadata: empty_metadata(),
                    },
                ],
                now_unix_ms: 1_797_000_000_000,
            },
        ))
        .unwrap();

    let WorkQueueResponse::PacketEnqueued(items) = resp else {
        panic!("expected PacketEnqueued");
    };
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].item.enqueued_at_claim_seq, 9);
    assert!(items[0].auto_dependency_ids.is_empty());
    assert_eq!(items[1].item.enqueued_at_claim_seq, 9);
    assert_eq!(items[1].auto_dependency_ids, vec![slice_1_id]);
    assert_eq!(*scripted.commits.lock().unwrap(), vec![true]);
}

#[allow(clippy::too_many_arguments)]
fn fixture_claim_binding_row(
    claim_id: Uuid,
    owner_id: &str,
    project_alias: &str,
    visibility_boundary: &str,
    work_item_id: Uuid,
    claimed_by: &str,
    workspace_order_lease: Uuid,
    writer_job_uid: Uuid,
    claimed_at: DateTime<Utc>,
) -> DatabaseRow {
    DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_id", Type::UUID, &claim_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner_id),
        FixtureColumn::new("project_alias", Type::TEXT, &project_alias),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &visibility_boundary),
        FixtureColumn::new("work_item_id", Type::UUID, &work_item_id),
        FixtureColumn::new("claimed_by", Type::TEXT, &claimed_by),
        FixtureColumn::new("workspace_order_lease", Type::UUID, &workspace_order_lease),
        FixtureColumn::new("writer_job_uid", Type::UUID, &writer_job_uid),
        FixtureColumn::new("claimed_at", Type::TIMESTAMPTZ, &claimed_at),
    ])
}

#[test]
fn pg_work_queue_claim_writes_workspace_binding_in_same_tx_and_supports_join_lookups() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let item_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let order_lease = Uuid::new_v4();
    let job_uid = Uuid::new_v4();
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();

    // 1. bind RLS
    scripted.push(Ok(StatementResult::Affected(1)));
    // 2. upsert project_claim_sequences
    scripted.push(Ok(StatementResult::Affected(0)));
    // 3. read claim_seq = 2
    let seq_before: i64 = 2;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_before),
    ])])));
    // 4. CLAIM_NEXT_WORK_ITEM_SQL -> item_id
    let version: i64 = 1;
    let dyn_rank: i64 = 10;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("dynamic_rank", Type::INT8, &dyn_rank),
    ])])));
    // 5. UPDATE work_items -> in_progress
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        10,
        0,
        Some("forge_coding_worker:agy"),
        Some(lease_token),
        vec![],
        2,
        ts,
        None,
    )])));
    // 6. UPDATE project_claim_sequences -> 3
    let seq_after: i64 = 3;
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_after),
    ])])));
    // 7. INSERT INTO forge_kernel.work_claim_workspace_bindings inside SAME claim tx
    let binding_row = fixture_claim_binding_row(
        lease_token,
        "mission-control",
        "homelab",
        "internal",
        item_id,
        "forge_coding_worker:agy",
        order_lease,
        job_uid,
        ts,
    );
    scripted.push(Ok(StatementResult::Rows(vec![binding_row])));

    let resp = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token,
            lease_ttl_secs: 600,
            now_unix_ms: 1_797_000_000_000,
            workspace_binding: Some(ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: order_lease,
                correlation_id: None,
                writer_job_uid: Some(job_uid),
            }),
        }))
        .unwrap();

    let WorkQueueResponse::Claimed(Some(claimed)) = resp else {
        panic!("expected Claimed(Some)");
    };
    let binding = claimed
        .workspace_binding
        .expect("claim must decode returned workspace binding");
    assert_eq!(binding.claim_id, lease_token);
    assert_eq!(binding.work_item_id, item_id);
    assert_eq!(binding.workspace_order_lease, order_lease);
    assert_eq!(binding.writer_job_uid, Some(job_uid));
    assert_eq!(*scripted.commits.lock().unwrap(), vec![true]);

    let sqls = scripted.recorded_sqls();
    assert_eq!(sqls.len(), 7);
    assert!(sqls[6].contains("INSERT INTO forge_kernel.work_claim_workspace_bindings"));

    // Verify lookup by claim_id, workspace_order_lease, and writer_job_uid.
    for req in [
        WorkQueueRequest::GetClaimWorkspaceBinding {
            claim_id: lease_token,
        },
        WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
            workspace_order_lease: order_lease,
        },
        WorkQueueRequest::FindClaimBindingByWriterJobUid {
            writer_job_uid: job_uid,
        },
    ] {
        scripted.push(Ok(StatementResult::Affected(1)));
        scripted.push(Ok(StatementResult::Rows(vec![fixture_claim_binding_row(
            lease_token,
            "mission-control",
            "homelab",
            "internal",
            item_id,
            "forge_coding_worker:agy",
            order_lease,
            job_uid,
            ts,
        )])));
        assert_eq!(
            store.execute(req).unwrap(),
            WorkQueueResponse::ClaimWorkspaceBinding(Some(binding.clone()))
        );
    }

    scripted.push(Ok(StatementResult::Affected(1)));
    scripted.push(Ok(StatementResult::Rows(vec![fixture_claim_binding_row(
        lease_token,
        "mission-control",
        "homelab",
        "internal",
        item_id,
        "forge_coding_worker:agy",
        order_lease,
        job_uid,
        ts,
    )])));
    assert_eq!(
        store
            .execute(WorkQueueRequest::ListClaimWorkspaceBindings {
                work_item_id: item_id
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBindings(vec![binding])
    );
}

#[test]
fn pg_work_queue_claim_rolls_back_on_duplicate_workspace_binding_unique_violation() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let item_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let ts = DateTime::from_timestamp_millis(1_797_000_000_000).unwrap();
    let seq_before: i64 = 1;
    let seq_after: i64 = 2;
    let version: i64 = 1;
    let dyn_rank: i64 = 10;

    scripted.push(Ok(StatementResult::Affected(1)));
    scripted.push(Ok(StatementResult::Affected(0)));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_before),
    ])])));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("dynamic_rank", Type::INT8, &dyn_rank),
    ])])));
    scripted.push(Ok(StatementResult::Rows(vec![fixture_work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        10,
        0,
        Some("forge_coding_worker:agy"),
        Some(lease_token),
        vec![],
        2,
        ts,
        None,
    )])));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_after),
    ])])));
    scripted.push(Err(AdapterError::Sql {
        state: Some("23505".into()),
        message: "duplicate key value violates unique constraint work_claim_workspace_bindings_order_lease_uidx".into(),
    }));

    let err = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token,
            lease_ttl_secs: 600,
            now_unix_ms: 1_797_000_000_000,
            workspace_binding: Some(ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: Uuid::new_v4(),
                correlation_id: None,
                writer_job_uid: Some(Uuid::new_v4()),
            }),
        }))
        .unwrap_err();
    assert!(matches!(err, WorkQueueError::Conflict(_)));
    assert_eq!(*scripted.commits.lock().unwrap(), vec![false]);
}
