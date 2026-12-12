//! Scripted-transaction unit tests for `PgDefectDlqStore`.

use super::*;
use crate::io_client::{
    FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
};
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio_postgres::types::Type;

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
        }
    }
    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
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
            .expect("unexpected SQL in ScriptedTx")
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
        body(&mut tx)
    }
}

fn fixture_defect_row(
    defect_id: Uuid,
    turn_id: Uuid,
    status: &str,
    assigned_agent: Option<&str>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    repair_attempts: i16,
) -> DatabaseRow {
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let failed_tier = "rc".to_owned();
    let required_order = 3i16;
    let anchor = "a".repeat(40);
    let tree = "1".repeat(40);
    let culprit = "b".repeat(40);
    let author = "agy".to_owned();
    let branch = "refs/heads/feature/agy".to_owned();
    let repro = "rc-smoke".to_owned();
    let summary = "rc-smoke failed".to_owned();
    let artifact = "f".repeat(64);
    let status = status.to_owned();
    let assigned = assigned_agent.map(str::to_owned);
    let max_attempts = 3i16;
    let no_progress = 0i16;
    let last_tree: Option<String> = None;
    let resolved_by: Option<String> = None;
    let created = ms_to_utc(1_796_950_000_000).unwrap();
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
        FixtureColumn::new("assigned_agent", Type::TEXT, &assigned),
        FixtureColumn::new("lease_token", Type::UUID, &lease_token),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &lease_expires_at),
        FixtureColumn::new("repair_attempts", Type::INT2, &repair_attempts),
        FixtureColumn::new("max_attempts", Type::INT2, &max_attempts),
        FixtureColumn::new("no_progress_streak", Type::INT2, &no_progress),
        FixtureColumn::new("last_attempt_tree_sha", Type::TEXT, &last_tree),
        FixtureColumn::new("resolved_by_oid", Type::TEXT, &resolved_by),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &created),
    ])
}

#[test]
fn pg_defect_dlq_claim_and_settle_bind_rls_and_emit_unclaimed_outbox() {
    let tx = Arc::new(ScriptedTx::new());
    let defect_id = Uuid::from_u128(101);
    let turn_id = Uuid::from_u128(100);
    let now_ms = 1_796_950_010_000;
    let store = PgDefectDlqStore::with_transactions_and_clock(
        "mission-control",
        tx.clone(),
        Arc::new(move || now_ms),
    );

    // Claim: 1. set_config RLS, 2. SELECT FOR UPDATE SKIP LOCKED, 3. UPDATE claimed
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect_id, turn_id, "open", None, None, None, 0,
    )])));
    tx.push(Ok(StatementResult::Affected(1)));

    let DlqResponse::Claimed(Some(claimed)) = store
        .execute(DlqRequest::Claim(DlqClaimRequest {
            agent: "agy".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 600,
        }))
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(claimed.defect_id, defect_id);
    assert_eq!(claimed.assigned_agent, "agy");
    assert_eq!(claimed.repair_branch(), "refs/heads/feature/agy");

    // Settle with spent budget -> unclaimed_pool + outbox insert:
    // 1. set_config RLS, 2. SELECT FOR UPDATE, 3. UPDATE branch_defects,
    // 4. UPDATE orchestrations RETURNING last_seq, 5. INSERT sub_events, 6. INSERT outbox
    let lease_exp = ms_to_utc(now_ms + 600_000).unwrap();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect_id,
        turn_id,
        "claimed",
        Some("agy"),
        Some(claimed.lease_token),
        Some(lease_exp),
        2,
    )])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("last_seq", Type::INT8, &2i64),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));

    let DlqResponse::Settled(receipt) = store
        .execute(DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: claimed.lease_token,
            agent: "agy".into(),
            outcome: DlqSettleOutcome::EscalateBudgetSpent {
                attempt_tree_sha: Some("4".repeat(40)),
                summary: "budget exhausted".into(),
            },
        }))
        .unwrap()
    else {
        panic!("expected Settled");
    };
    assert_eq!(receipt.status, DefectStatus::UnclaimedPool);
    assert_eq!(
        receipt.notification.as_ref().map(|n| n.subject.as_str()),
        Some("forge.defects.rc.unclaimed")
    );

    let sqls = tx.sqls.lock().unwrap();
    assert!(sqls[0].contains("set_config('forge.kernel_owner'"));
    assert!(sqls[1].contains("FOR UPDATE SKIP LOCKED"));
    assert!(sqls
        .iter()
        .any(|s| s.contains("INSERT INTO forge_kernel.sub_events")));
    assert!(sqls
        .iter()
        .any(|s| s.contains("INSERT INTO forge_kernel.outbox")));
}

#[test]
fn pg_defect_dlq_rejects_expired_lease_and_precheck_on_resolved_row() {
    let tx = Arc::new(ScriptedTx::new());
    let defect_id = Uuid::from_u128(102);
    let turn_id = Uuid::from_u128(103);
    let token = Uuid::from_u128(104);
    let now_ms = 1_796_950_500_000;
    let store = PgDefectDlqStore::with_transactions_and_clock(
        "mission-control",
        tx.clone(),
        Arc::new(move || now_ms),
    );

    let expired_at = ms_to_utc(now_ms - 1_000).unwrap();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect_id,
        turn_id,
        "claimed",
        Some("agy"),
        Some(token),
        Some(expired_at),
        0,
    )])));
    let err = store
        .execute(DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: token,
            agent: "agy".into(),
            outcome: DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid: "c".repeat(40),
                repair_tree_sha: "3".repeat(40),
                summary: None,
            },
        }))
        .unwrap_err();
    assert!(matches!(err, DlqError::LeaseExpired(_)));

    // Precheck failure on an already-resolved row fails closed without UPDATE.
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect_id,
        turn_id,
        "resolved",
        Some("agy"),
        None,
        None,
        1,
    )])));
    let err = store
        .record_precheck_failure(defect_id, Some(&"5".repeat(40)))
        .unwrap_err();
    assert!(matches!(err, DlqError::NotFound(_)));
}
