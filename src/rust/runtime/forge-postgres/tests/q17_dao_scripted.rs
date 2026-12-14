#![cfg(feature = "test-doubles")]
//! Q17 Slice 2 scripted-transaction behavioral tests for `forge-postgres` DAOs:
//! - `PgWorkQueueStore` (`dao/work_queue.rs`)
//! - `PgDefectDlqStore` RCA & DLQ (`dao/defect_rca.rs`, `dao/defect_dlq.rs`)
//! - `PgGuardianStore` Stage-1 feature merge (`dao/branch_guardian_feature_merge.rs`)

use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_postgres::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use forge_postgres::{
    AdapterError, PgDefectDlqStore, PgGuardianStore, PgWorkQueueStore, Tx,
};
use forge_work::branch_guardian::dlq::{DefectCode, DefectRca, DefectStage, DlqError, QaRepairIntake};
use forge_work::branch_guardian::feature_merge::{MergedMain, TransitionBlockDecision};
use forge_work::branch_guardian::{GuardianError, Revision};
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    empty_metadata, AdvanceStageInput, BlockKind, ClaimWorkInput,
    ClaimWorkspaceOrderBindingInput, DoraMetricsQuery, OpenBlockDecisionInput,
    RecordStageFactInput, ResolveBlockDecisionInput, StageFact, TerminalOutcome,
    TerminalSettleInput, TocTelemetryQuery, WorkQueueError, WorkQueueRequest,
    WorkQueueResponse, WorkState,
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

    fn take_sqls(&self) -> Vec<String> {
        std::mem::take(&mut *self.sqls.lock().unwrap())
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
        let res = body(&mut tx);
        self.commits.lock().unwrap().push(res.is_ok());
        res
    }
}

fn ts_now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_797_000_000_000).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn work_item_row(
    work_item_id: Uuid,
    work_state: &str,
    terminal_outcome: Option<&str>,
    candidate_tree_sha: Option<&str>,
    version: i64,
    claimed_by: Option<&str>,
    lease_token: Option<Uuid>,
    settled_at: Option<DateTime<Utc>>,
    metadata: Value,
) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let none_uuid: Option<Uuid> = None;
    let none_str: Option<String> = None;
    let work_kind = "feature".to_owned();
    let title = "Queue item".to_owned();
    let state = work_state.to_owned();
    let outcome = terminal_outcome.map(str::to_owned);
    let tree = candidate_tree_sha.map(str::to_owned);
    let req_cap = "coding.task.execute".to_owned();
    let base_rank: i32 = 10;
    let enq_seq: i64 = 0;
    let claimed_by_s = claimed_by.map(str::to_owned);
    let claimed_at = claimed_by.map(|_| ts);
    let lease_exp = lease_token.map(|_| ts);
    let touched: Vec<String> = vec![];
    let intake = Some("work.backlog.enqueue@1".to_owned());

    DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &work_item_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("correlation_id", Type::UUID, &none_uuid),
        FixtureColumn::new("parent_work_item_id", Type::UUID, &none_uuid),
        FixtureColumn::new("work_key", Type::TEXT, &none_str),
        FixtureColumn::new("work_kind", Type::TEXT, &work_kind),
        FixtureColumn::new("title", Type::TEXT, &title),
        FixtureColumn::new("work_state", Type::TEXT, &state),
        FixtureColumn::new("terminal_outcome", Type::TEXT, &outcome),
        FixtureColumn::new("candidate_tree_sha", Type::TEXT, &tree),
        FixtureColumn::new("candidate_commit_oid", Type::TEXT, &none_str),
        FixtureColumn::new("owner_agent", Type::TEXT, &none_str),
        FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
        FixtureColumn::new("base_rank", Type::INT4, &base_rank),
        FixtureColumn::new("enqueued_at_claim_seq", Type::INT8, &enq_seq),
        FixtureColumn::new("required_capability", Type::TEXT, &req_cap),
        FixtureColumn::new("claimed_by", Type::TEXT, &claimed_by_s),
        FixtureColumn::new("claimed_at", Type::TIMESTAMPTZ, &claimed_at),
        FixtureColumn::new("lease_token", Type::UUID, &lease_token),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &lease_exp),
        FixtureColumn::new("touched_files", Type::TEXT_ARRAY, &touched),
        FixtureColumn::new("intake_kind", Type::TEXT, &intake),
        FixtureColumn::new("idempotency_key", Type::TEXT, &none_str),
        FixtureColumn::new("version", Type::INT8, &version),
        FixtureColumn::new("state_entered_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("settled_at", Type::TIMESTAMPTZ, &settled_at),
        FixtureColumn::new("metadata", Type::JSONB, &metadata),
    ])
}

fn stage_fact_row(fact_id: Uuid, fact: &str, tree: &str) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let tree_s = tree.to_owned();
    let none_str: Option<String> = None;
    let none_uuid: Option<Uuid> = None;
    let fact_s = fact.to_owned();
    let actor = "guardian".to_owned();
    let ev = "ev://fact".to_owned();
    let meta = empty_metadata();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("fact_id", Type::UUID, &fact_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("candidate_tree_sha", Type::TEXT, &tree_s),
        FixtureColumn::new("candidate_commit_oid", Type::TEXT, &none_str),
        FixtureColumn::new("work_item_id", Type::UUID, &none_uuid),
        FixtureColumn::new("stage_fact", Type::TEXT, &fact_s),
        FixtureColumn::new("actor_id", Type::TEXT, &actor),
        FixtureColumn::new("evidence_ref", Type::TEXT, &ev),
        FixtureColumn::new("artifact_sha256", Type::TEXT, &none_str),
        FixtureColumn::new("correlation_id", Type::UUID, &none_uuid),
        FixtureColumn::new("metadata", Type::JSONB, &meta),
        FixtureColumn::new("recorded_at", Type::TIMESTAMPTZ, &ts),
    ])
}

fn block_decision_row(
    decision_id: Uuid,
    work_item_id: Uuid,
    resolved_at: Option<DateTime<Utc>>,
    resolved_by: Option<&str>,
) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let none_uuid: Option<Uuid> = None;
    let transition = "stage1_verify->stage2_main".to_owned();
    let from = Some("stage1_verify".to_owned());
    let to = Some("stage2_main".to_owned());
    let kind = "authorization_gate".to_owned();
    let rule = "gate.release".to_owned();
    let pol = "sdlc-v1".to_owned();
    let ev = Some("ev://blk".to_owned());
    let res = Some("awaiting approval".to_owned());
    let res_by = resolved_by.map(str::to_owned);
    let meta = empty_metadata();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &decision_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("work_item_id", Type::UUID, &work_item_id),
        FixtureColumn::new("correlation_id", Type::UUID, &none_uuid),
        FixtureColumn::new("transition", Type::TEXT, &transition),
        FixtureColumn::new("from_state", Type::TEXT, &from),
        FixtureColumn::new("to_state", Type::TEXT, &to),
        FixtureColumn::new("block_kind", Type::TEXT, &kind),
        FixtureColumn::new("rule_id", Type::TEXT, &rule),
        FixtureColumn::new("policy_version", Type::TEXT, &pol),
        FixtureColumn::new("evidence_ref", Type::TEXT, &ev),
        FixtureColumn::new("resolution", Type::TEXT, &res),
        FixtureColumn::new("blocked_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("resolved_at", Type::TIMESTAMPTZ, &resolved_at),
        FixtureColumn::new("resolved_by", Type::TEXT, &res_by),
        FixtureColumn::new("metadata", Type::JSONB, &meta),
    ])
}

fn claim_binding_row(claim_id: Uuid, work_item_id: Uuid, order_lease: Uuid) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let boundary = "internal".to_owned();
    let by = "worker:agy".to_owned();
    let job: Option<Uuid> = None;
    DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_id", Type::UUID, &claim_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &boundary),
        FixtureColumn::new("work_item_id", Type::UUID, &work_item_id),
        FixtureColumn::new("claimed_by", Type::TEXT, &by),
        FixtureColumn::new("workspace_order_lease", Type::UUID, &order_lease),
        FixtureColumn::new("writer_job_uid", Type::UUID, &job),
        FixtureColumn::new("claimed_at", Type::TIMESTAMPTZ, &ts),
    ])
}

#[test]
fn pg_work_queue_record_stage_fact_advance_settle_blocks_queries_and_correlated_claim() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        tx.clone(),
    );
    let tree = "a".repeat(40);
    let item_id = Uuid::new_v4();
    let fact_id = Uuid::new_v4();
    let decision_id = Uuid::new_v4();
    let one: i32 = 1;

    // 0) External boundary store refuses Internal stage fact
    let ext_store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::External,
        tx.clone(),
    );
    assert!(matches!(
        ext_store.execute(WorkQueueRequest::RecordStageFact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree.clone(),
            candidate_commit_oid: None,
            work_item_id: None,
            stage_fact: StageFact::Merged,
            actor_id: "guardian".into(),
            evidence_ref: "ev://1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: 1_797_000_000_000,
        })),
        Err(WorkQueueError::Unauthorized(_))
    ));

    // 1) RecordStageFact: fresh insert, conflict replay, conflict missing row
    let sf_req = RecordStageFactInput {
        project_alias: "homelab".into(),
        visibility_boundary: VisibilityBoundary::Internal,
        candidate_tree_sha: tree.clone(),
        candidate_commit_oid: None,
        work_item_id: Some(item_id),
        stage_fact: StageFact::Merged,
        actor_id: "guardian".into(),
        evidence_ref: "ev://1".into(),
        artifact_sha256: None,
        correlation_id: None,
        metadata: empty_metadata(),
        now_unix_ms: 1_797_000_000_000,
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![stage_fact_row(
        fact_id, "merged", &tree,
    )])));
    let WorkQueueResponse::StageFactRecorded {
        fact,
        already_recorded,
    } = store
        .execute(WorkQueueRequest::RecordStageFact(sf_req.clone()))
        .unwrap()
    else {
        panic!("expected StageFactRecorded");
    };
    assert_eq!(fact.fact_id, fact_id);
    assert!(!already_recorded);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![stage_fact_row(
        fact_id, "merged", &tree,
    )])));
    let WorkQueueResponse::StageFactRecorded {
        already_recorded, ..
    } = store
        .execute(WorkQueueRequest::RecordStageFact(sf_req.clone()))
        .unwrap()
    else {
        panic!("expected replayed StageFactRecorded");
    };
    assert!(already_recorded);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::RecordStageFact(sf_req)),
        Err(WorkQueueError::Store(_))
    ));

    // 2) AdvanceStage: not found, stale version, blocked, missing tree, missing fact, success -> Done, CAS conflict
    let adv = |ver: i64, target: WorkState, tree_opt: Option<String>| AdvanceStageInput {
        work_item_id: item_id,
        expected_version: ver,
        target_state: target,
        candidate_tree_sha: tree_opt,
        candidate_commit_oid: None,
        now_unix_ms: 1_797_000_000_000,
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            1,
            WorkState::Stage1Verify,
            Some(tree.clone())
        ))),
        Err(WorkQueueError::NotFound(_))
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        5,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            1,
            WorkState::Stage1Verify,
            Some(tree.clone())
        ))),
        Err(WorkQueueError::Conflict(_))
    ));

    // Open block prevents advance
    let blk_kind = "authorization_gate".to_owned();
    let blk_rule = "gate.deploy".to_owned();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        1,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &decision_id),
        FixtureColumn::new("block_kind", Type::TEXT, &blk_kind),
        FixtureColumn::new("rule_id", Type::TEXT, &blk_rule),
    ])])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            1,
            WorkState::Stage1Verify,
            Some(tree.clone())
        ))),
        Err(WorkQueueError::Blocked { .. })
    ));

    // Missing candidate_tree_sha for Stage1Verify
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        1,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            1,
            WorkState::Stage1Verify,
            None
        ))),
        Err(WorkQueueError::Validation(_))
    ));

    // Missing stage fact on Stage1Verify -> Stage2Main
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage1_verify",
        None,
        Some(&tree),
        2,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            2,
            WorkState::Stage2Main,
            None
        ))),
        Err(WorkQueueError::MissingStageFact {
            missing_fact: StageFact::Merged,
            ..
        })
    ));

    // Stage4Qa -> Done with Deployed + QaPassed succeeds; CAS conflict returns Conflict
    let ok_one = || {
        StatementResult::Rows(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
            "?column?",
            Type::INT4,
            &one,
        )])])
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage4_qa",
        None,
        Some(&tree),
        4,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(ok_one()));
    tx.push(Ok(ok_one()));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "done",
        Some("completed"),
        Some(&tree),
        5,
        None,
        None,
        Some(ts_now()),
        empty_metadata(),
    )])));
    let WorkQueueResponse::Advanced(done_item) = store
        .execute(WorkQueueRequest::AdvanceStage(adv(4, WorkState::Done, None)))
        .unwrap()
    else {
        panic!("expected Advanced");
    };
    assert_eq!(done_item.work_state, WorkState::Done);

    // CAS conflict on advance UPDATE RETURNING empty
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "in_progress",
        None,
        Some(&tree),
        1,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::AdvanceStage(adv(
            1,
            WorkState::Stage1Verify,
            Some(tree.clone())
        ))),
        Err(WorkQueueError::Conflict(_))
    ));

    // 3) SettleTerminal: not found, stale version, already terminal, completed from wrong state,
    //    completed blocked, completed missing tree, completed success, CAS conflict
    let settle = |ver: i64, outcome: TerminalOutcome| TerminalSettleInput {
        work_item_id: item_id,
        expected_version: ver,
        outcome,
        now_unix_ms: 1_797_000_000_000,
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            1,
            TerminalOutcome::Cancelled
        ))),
        Err(WorkQueueError::NotFound(_))
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "queued",
        None,
        None,
        2,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            1,
            TerminalOutcome::Cancelled
        ))),
        Err(WorkQueueError::Conflict(_))
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "done",
        Some("completed"),
        Some(&tree),
        5,
        None,
        None,
        Some(ts_now()),
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            5,
            TerminalOutcome::Cancelled
        ))),
        Err(WorkQueueError::InvalidTransition { .. })
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage2_main",
        None,
        Some(&tree),
        3,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            3,
            TerminalOutcome::Completed
        ))),
        Err(WorkQueueError::InvalidTransition { .. })
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage4_qa",
        None,
        Some(&tree),
        4,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &decision_id),
        FixtureColumn::new("block_kind", Type::TEXT, &blk_kind),
        FixtureColumn::new("rule_id", Type::TEXT, &blk_rule),
    ])])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            4,
            TerminalOutcome::Completed
        ))),
        Err(WorkQueueError::Blocked { .. })
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage4_qa",
        None,
        Some(&tree),
        4,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(ok_one()));
    tx.push(Ok(ok_one()));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::SettleTerminal(settle(
            4,
            TerminalOutcome::Completed
        ))),
        Err(WorkQueueError::Conflict(_))
    ));

    // 4) OpenBlockDecision (not found, terminal, empty returning) & ResolveBlockDecision (ok + conflict)
    let open_blk = OpenBlockDecisionInput {
        decision_id: Some(decision_id),
        work_item_id: item_id,
        correlation_id: None,
        transition: "stage1_verify->stage2_main".into(),
        to_state: Some(WorkState::Stage2Main),
        block_kind: BlockKind::AuthorizationGate,
        rule_id: "gate.release".into(),
        policy_version: "sdlc-v1".into(),
        evidence_ref: Some("ev://blk".into()),
        resolution: Some("awaiting".into()),
        metadata: empty_metadata(),
        now_unix_ms: 1_797_000_000_000,
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::OpenBlockDecision(open_blk.clone())),
        Err(WorkQueueError::NotFound(_))
    ));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "done",
        Some("completed"),
        Some(&tree),
        5,
        None,
        None,
        Some(ts_now()),
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::OpenBlockDecision(open_blk.clone())),
        Err(WorkQueueError::InvalidTransition { .. })
    ));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "stage1_verify",
        None,
        Some(&tree),
        2,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::OpenBlockDecision(open_blk)),
        Err(WorkQueueError::Store(_))
    ));

    let res_blk = ResolveBlockDecisionInput {
        decision_id,
        resolved_by: "leo".into(),
        resolution: Some("approved".into()),
        now_unix_ms: 1_797_000_000_000,
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![block_decision_row(
        decision_id,
        item_id,
        Some(ts_now()),
        Some("leo"),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::ResolveBlockDecision(res_blk.clone())),
        Ok(WorkQueueResponse::BlockResolved(_))
    ));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::ResolveBlockDecision(res_blk)),
        Err(WorkQueueError::Conflict(_))
    ));

    // 5) Read queries: GetWorkItem, ListDependencies, ListOpenBlocks, CurrentClaimSeq, empty DORA/TOC
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "queued",
        None,
        None,
        1,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    assert!(matches!(
        store.execute(WorkQueueRequest::GetWorkItem {
            work_item_id: item_id
        }),
        Ok(WorkQueueResponse::WorkItem(Some(_)))
    ));

    let dep_on = Uuid::new_v4();
    let owner_s = "mission-control".to_owned();
    let proj_s = "homelab".to_owned();
    let req_fact = "merged".to_owned();
    let ts = ts_now();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("owner_id", Type::TEXT, &owner_s),
        FixtureColumn::new("project_alias", Type::TEXT, &proj_s),
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("depends_on_work_item_id", Type::UUID, &dep_on),
        FixtureColumn::new("required_stage_fact", Type::TEXT, &req_fact),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
    ])])));
    let WorkQueueResponse::Dependencies(deps) = store
        .execute(WorkQueueRequest::ListDependencies {
            work_item_id: item_id,
        })
        .unwrap()
    else {
        panic!("expected Dependencies");
    };
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].depends_on_work_item_id, dep_on);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![block_decision_row(
        decision_id,
        item_id,
        None,
        None,
    )])));
    let WorkQueueResponse::OpenBlocks(blks) = store
        .execute(WorkQueueRequest::ListOpenBlocks {
            work_item_id: item_id,
        })
        .unwrap()
    else {
        panic!("expected OpenBlocks");
    };
    assert_eq!(blks.len(), 1);

    let seq_val: i64 = 7;
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq_val),
    ])])));
    assert_eq!(
        store
            .execute(WorkQueueRequest::CurrentClaimSeq {
                project_alias: "homelab".into()
            })
            .unwrap(),
        WorkQueueResponse::ClaimSeq(7)
    );
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store
            .execute(WorkQueueRequest::CurrentClaimSeq {
                project_alias: "homelab".into()
            })
            .unwrap(),
        WorkQueueResponse::ClaimSeq(0)
    );

    // Empty DORA & TOC telemetry defaults
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    let WorkQueueResponse::DoraMetrics(dora) = store
        .execute(WorkQueueRequest::ReadDoraMetrics(DoraMetricsQuery::new(
            "homelab",
        )))
        .unwrap()
    else {
        panic!("expected DoraMetrics");
    };
    assert_eq!(dora.deployment_count, 0);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    let WorkQueueResponse::TocTelemetry(toc) = store
        .execute(WorkQueueRequest::ReadTocTelemetry(TocTelemetryQuery::new(
            "homelab",
            true,
            1_797_000_000_000,
        )))
        .unwrap()
    else {
        panic!("expected TocTelemetry");
    };
    assert_eq!(toc.authorization_gate_summary.total_gate_decisions, 0);

    // 6) Correlated ClaimNext with workspace_binding: 0 matches -> ClaimSelection,
    //    lock_workspace_claim_order -> None (Conflict), and full happy path superseding stale binding
    let corr_id = Uuid::new_v4();
    let order_lease = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let claim_req = ClaimWorkInput {
        project_alias: "homelab".into(),
        principal_id: "worker:agy".into(),
        lease_token,
        lease_ttl_secs: 600,
        now_unix_ms: 1_797_000_000_000,
        workspace_binding: Some(ClaimWorkspaceOrderBindingInput::reserve(
            corr_id,
            order_lease,
        )),
    };
    let seq0: i64 = 0;
    let seq1: i64 = 1;
    let ver1: i64 = 1;
    let dyn_r: i64 = 10;

    // 0 correlation matches -> ClaimSelection
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq0),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.execute(WorkQueueRequest::ClaimNext(claim_req.clone())),
        Err(WorkQueueError::ClaimSelection { matches: 0, .. })
    ));

    // lock_workspace_claim_order returns None -> Conflict
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq0),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
    ])])));
    tx.push(Ok(StatementResult::OptionalRow(None)));
    assert!(matches!(
        store.execute(WorkQueueRequest::ClaimNext(claim_req.clone())),
        Err(WorkQueueError::Conflict(_))
    ));

    // Happy path correlated claim
    let agent = "agy".to_owned();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq0),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
    ])])));
    tx.push(Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
        vec![FixtureColumn::new("lock", Type::TEXT, &agent)],
    )))));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("work_item_id", Type::UUID, &item_id),
        FixtureColumn::new("version", Type::INT8, &ver1),
        FixtureColumn::new("dynamic_rank", Type::INT8, &dyn_r),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        item_id,
        "in_progress",
        None,
        None,
        2,
        Some("worker:agy"),
        Some(lease_token),
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq1),
    ])])));
    tx.push(Ok(StatementResult::Affected(1))); // supersede old unbound binding
    tx.push(Ok(StatementResult::Rows(vec![claim_binding_row(
        lease_token,
        item_id,
        order_lease,
    )])));
    let WorkQueueResponse::Claimed(Some(claimed)) = store
        .execute(WorkQueueRequest::ClaimNext(claim_req))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed.claim_seq_after, 1);
    assert_eq!(
        claimed.workspace_binding.unwrap().workspace_order_lease,
        order_lease
    );
}

fn sample_rca(
    rca_id: Uuid,
    work_item_id: Uuid,
    decision_id: Option<Uuid>,
    tree: &str,
) -> DefectRca {
    DefectRca {
        rca_id,
        defect_id: None,
        work_item_id: Some(work_item_id),
        transition_block_decision_id: decision_id,
        project_alias: "homelab".into(),
        candidate_tree_sha: Some(tree.to_string()),
        what_failed: "Stage-4 UI QA assertion failed on Workbench".into(),
        introduced_in: "commit abcdef".into(),
        discovery_source: "stage4_qa".into(),
        caught_at_stage: DefectStage::Qa,
        expected_catch_stage: DefectStage::Feature,
        defect_codes: vec![DefectCode::Gov03],
        escape_root_cause: "Missing Stage-1 contract scenario".into(),
        stage_ratchet_test: "tests/workbench_contract.rs".into(),
        evidence_artifact_sha256: Some("f".repeat(64)),
        created_by: "agy".into(),
    }
}

fn defect_row_fixture(defect_id: Uuid, turn_id: Uuid) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let failed_tier = "rc".to_owned();
    let required_order: i16 = 3;
    let anchor = "a".repeat(40);
    let tree = "1".repeat(40);
    let culprit = "b".repeat(40);
    let author = "agy".to_owned();
    let branch = "refs/heads/feature/agy".to_owned();
    let repro = "rc-smoke".to_owned();
    let summary = "rc failed".to_owned();
    let artifact = "f".repeat(64);
    let status = "open".to_owned();
    let none_str: Option<String> = None;
    let none_uuid: Option<Uuid> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    let zero: i16 = 0;
    let max_a: i16 = 3;
    DatabaseRow::fixture(vec![
        FixtureColumn::new("defect_id", Type::UUID, &defect_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("guardian_turn_id", Type::UUID, &turn_id),
        FixtureColumn::new("failed_tier", Type::TEXT, &failed_tier),
        FixtureColumn::new("required_order", Type::INT2, &required_order),
        FixtureColumn::new("healthy_anchor_oid", Type::TEXT, &anchor),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &tree),
        FixtureColumn::new("culprit_oid", Type::TEXT, &culprit),
        FixtureColumn::new("author_agent", Type::TEXT, &author),
        FixtureColumn::new("source_branch", Type::TEXT, &branch),
        FixtureColumn::new("repro_target", Type::TEXT, &repro),
        FixtureColumn::new("failure_summary", Type::TEXT, &summary),
        FixtureColumn::new("failure_artifact_sha256", Type::TEXT, &artifact),
        FixtureColumn::new("status", Type::TEXT, &status),
        FixtureColumn::new("assigned_agent", Type::TEXT, &none_str),
        FixtureColumn::new("lease_token", Type::UUID, &none_uuid),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &none_ts),
        FixtureColumn::new("repair_attempts", Type::INT2, &zero),
        FixtureColumn::new("max_attempts", Type::INT2, &max_a),
        FixtureColumn::new("no_progress_streak", Type::INT2, &zero),
        FixtureColumn::new("last_attempt_tree_sha", Type::TEXT, &none_str),
        FixtureColumn::new("resolved_by_oid", Type::TEXT, &none_str),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
    ])
}

#[test]
fn pg_defect_dlq_rca_enqueue_qa_repair_open_defect_and_resolve_defect() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgDefectDlqStore::with_transactions("mission-control", tx.clone());
    assert_eq!(store.owner_id(), "mission-control");

    let rca_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let decision_id = Uuid::new_v4();
    let tree = "a".repeat(40);
    let rca = sample_rca(rca_id, work_item_id, Some(decision_id), &tree);
    let rca_json = serde_json::to_value(&rca).unwrap();
    let one: i32 = 1;

    // 1) record_defect_rca: missing Stage-4 decision -> DlqError::Invalid
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.record_defect_rca(&rca),
        Err(DlqError::Invalid(_))
    ));

    // 2) record_defect_rca: valid Stage-4 decision + insert + identical load_rca -> Ok(())
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("?column?", Type::INT4, &one),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &rca_json),
    ])])));
    store.record_defect_rca(&rca).unwrap();

    // 3) record_defect_rca: conflicting stored RCA -> Invalid; empty load_rca -> NotFound
    let mut other_rca = rca.clone();
    other_rca.what_failed = "Different failure".into();
    let other_json = serde_json::to_value(&other_rca).unwrap();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("?column?", Type::INT4, &one),
    ])])));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &other_json),
    ])])));
    assert!(matches!(
        store.record_defect_rca(&rca),
        Err(DlqError::Invalid(_))
    ));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("?column?", Type::INT4, &one),
    ])])));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(matches!(
        store.record_defect_rca(&rca),
        Err(DlqError::NotFound(_))
    ));

    // 4) get_defect_rca: Some(rca), None, and invalid JSON -> Contract
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &rca_json),
    ])])));
    assert_eq!(store.get_defect_rca(rca_id).unwrap(), Some(rca.clone()));

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(store.get_defect_rca(rca_id).unwrap(), None);

    let bad_json = serde_json::json!({"not": "an rca"});
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &bad_json),
    ])])));
    assert!(matches!(
        store.get_defect_rca(rca_id),
        Err(DlqError::Contract(_))
    ));

    // 5) enqueue_qa_repair: happy path + mismatched metadata rejection
    let intake = QaRepairIntake {
        rca: rca.clone(),
        title: "Fix Stage-4 Workbench defect".into(),
        base_rank: 5,
        required_capability: "coding.task.execute".into(),
        touched_files: vec![],
        now_unix_ms: 1_797_000_000_000,
    };
    let expected_meta = intake.backlog_input().unwrap().metadata;
    let seq0: i64 = 0;

    // Tx 1: record_defect_rca; Tx 2: PgWorkQueueStore::enqueue_backlog (RLS, seq upsert, seq read, idempotency check, insert returning)
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("?column?", Type::INT4, &one),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &rca_json),
    ])])));
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Affected(0))); // INSERT project_claim_sequences
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq0),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![]))); // idempotency lookup
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        rca_id,
        "queued",
        None,
        None,
        1,
        None,
        None,
        None,
        expected_meta,
    )])));
    let enq = store.enqueue_qa_repair(&intake).unwrap();
    assert_eq!(enq.item.work_item_id, rca_id);

    // Mismatched metadata on replay -> DlqError::Invalid
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("?column?", Type::INT4, &one),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("doc", Type::JSONB, &rca_json),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("claim_seq", Type::INT8, &seq0),
    ])])));
    tx.push(Ok(StatementResult::Rows(vec![work_item_row(
        rca_id,
        "queued",
        None,
        None,
        1,
        None,
        None,
        None,
        empty_metadata(),
    )])));
    tx.push(Ok(StatementResult::Rows(vec![]))); // work_dependencies lookup on replay
    assert!(matches!(
        store.enqueue_qa_repair(&intake),
        Err(DlqError::Invalid(_))
    ));

    // 6) open_elevated_defect (Some, None, error) & resolve_defect (bad oid, ok, NotFound, error)
    let defect_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![defect_row_fixture(
        defect_id, turn_id,
    )])));
    let found = store
        .open_elevated_defect("homelab", "refs/heads/feature/agy")
        .unwrap()
        .unwrap();
    assert_eq!(found.defect_id, defect_id);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(store
        .open_elevated_defect("homelab", "refs/heads/feature/agy")
        .unwrap()
        .is_none());

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("pg down".into())));
    assert!(matches!(
        store.open_elevated_defect("homelab", "refs/heads/feature/agy"),
        Err(DlqError::Store(_))
    ));

    assert!(matches!(
        store.resolve_defect(defect_id, "not-a-sha"),
        Err(DlqError::Invalid(_))
    ));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    store.resolve_defect(defect_id, &"c".repeat(40)).unwrap();

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    assert!(matches!(
        store.resolve_defect(defect_id, &"c".repeat(40)),
        Err(DlqError::NotFound(_))
    ));
}

#[test]
fn pg_guardian_store_record_feature_merge_and_block_validation_replay_and_errors() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let event_id = Uuid::new_v4();
    let fact_id = Uuid::new_v4();

    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "agy".into(),
            namespace: "cicd".into(),
            claim: "forge-agy-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/agy".into(),
            head_sha: "1".repeat(40),
        },
        work_item_id: Uuid::new_v4(),
        pr_number: 42,
        candidate_tree_sha: "2".repeat(40),
        unit_test_run: StageOneArtifactRef {
            locator: "unit/42".into(),
            sha256: "a".repeat(64),
        },
        component_test_report: StageOneArtifactRef {
            locator: "component/42".into(),
            sha256: "b".repeat(64),
        },
    };
    let main = MergedMain {
        previous_oid: "3".repeat(40),
        revision: Revision {
            oid: "4".repeat(40),
            tree: "5".repeat(40),
        },
    };
    let block = TransitionBlockDecision {
        transition: "feature-to-main",
        rule_id: "stage1.unit-test-run",
        policy_version: "stage1-1".into(),
        evidence_ref: "unit/42".into(),
        resolution: "fix tests",
    };

    // Invalid inputs rejected without DB calls
    assert_eq!(
        store.record_feature_merge_block(Uuid::nil(), &ready, &block),
        Err(GuardianError::InvalidEvent)
    );
    assert_eq!(
        store.record_feature_merge(Uuid::nil(), &ready, "stage1-1", &main),
        Err(GuardianError::InvalidEvent)
    );
    assert_eq!(
        store.record_feature_merge(event_id, &ready, "", &main),
        Err(GuardianError::InvalidEvent)
    );
    let same_main = MergedMain {
        previous_oid: "4".repeat(40),
        revision: Revision {
            oid: "4".repeat(40),
            tree: "5".repeat(40),
        },
    };
    assert_eq!(
        store.record_feature_merge(event_id, &ready, "stage1-1", &same_main),
        Err(GuardianError::InvalidEvent)
    );

    // record_feature_merge_block: fresh insert (1) -> Ok(()), replay (0 + decision row) -> Ok(()),
    // and 0 inserted + empty select -> InvalidEvent
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    store
        .record_feature_merge_block(event_id, &ready, &block)
        .unwrap();

    let decision_id = Uuid::new_v4();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &decision_id),
    ])])));
    store
        .record_feature_merge_block(event_id, &ready, &block)
        .unwrap();

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store.record_feature_merge_block(event_id, &ready, &block),
        Err(GuardianError::InvalidEvent)
    );
    let _ = tx.take_sqls();

    // record_feature_merge: fresh insert (1) + advance work_items (1) -> Ok(())
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    store
        .record_feature_merge(event_id, &ready, "stage1-1", &main)
        .unwrap();
    let sqls = tx.take_sqls();
    assert!(sqls[1].contains("INSERT INTO forge_kernel.stage_facts"));
    assert!(sqls[2].contains("SET work_state = 'stage2_main'"));

    // record_feature_merge: idempotent replay (0 inserted, matching fact_id found) -> Ok(())
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("fact_id", Type::UUID, &fact_id),
    ])])));
    store
        .record_feature_merge(event_id, &ready, "stage1-1", &main)
        .unwrap();

    // record_feature_merge: superseded assignment (0 inserted, empty select) -> InvalidEvent
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store.record_feature_merge(event_id, &ready, "stage1-1", &main),
        Err(GuardianError::InvalidEvent)
    );

    // record_feature_merge: UPDATE work_items affects 0 -> Port (rollback)
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(0)));
    assert_eq!(
        store.record_feature_merge(event_id, &ready, "stage1-1", &main),
        Err(GuardianError::Port)
    );
}
