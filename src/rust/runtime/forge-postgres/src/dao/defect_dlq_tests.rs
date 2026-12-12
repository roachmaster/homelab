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
    commits: Mutex<Vec<bool>>,
    outbox_parameters: Mutex<Vec<String>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            commits: Mutex::new(Vec::new()),
            outbox_parameters: Mutex::new(Vec::new()),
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
        if stmt.sql.contains("INSERT INTO forge_kernel.outbox") {
            self.0
                .outbox_parameters
                .lock()
                .unwrap()
                .push(format!("{:?}", stmt.parameters));
        }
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
        let result = body(&mut tx);
        self.commits.lock().unwrap().push(result.is_ok());
        result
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
    defect_row_with_progress(
        defect_id,
        turn_id,
        status,
        assigned_agent,
        lease_token,
        lease_expires_at,
        repair_attempts,
        3,
        0,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn defect_row_with_progress(
    defect_id: Uuid,
    turn_id: Uuid,
    status: &str,
    assigned_agent: Option<&str>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    repair_attempts: i16,
    max_attempts: i16,
    no_progress: i16,
    last_tree: Option<String>,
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
    let clock_tx = tx.clone();
    let store = PgDefectDlqStore::with_transactions_and_clock(
        "mission-control",
        tx.clone(),
        Arc::new(move || {
            if clock_tx
                .sqls
                .lock()
                .unwrap()
                .iter()
                .any(|sql| sql.contains("FOR UPDATE"))
            {
                now_ms + 2_000
            } else {
                now_ms
            }
        }),
    );

    let expired_at = ms_to_utc(now_ms + 1_000).unwrap();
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

#[test]
fn failed_dlq_settlement_aborts_the_ledger_update() {
    let tx = Arc::new(ScriptedTx::new());
    let defect = Uuid::from_u128(101);
    let token = Uuid::from_u128(102);
    let now = 1_796_950_500_000;
    let store = PgDefectDlqStore::with_transactions_and_clock(
        "mission-control",
        tx.clone(),
        Arc::new(move || now),
    );
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect,
        Uuid::from_u128(103),
        "claimed",
        Some("agy"),
        Some(token),
        Some(ms_to_utc(now + 600_000).unwrap()),
        0,
    )])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));

    let result = store.execute(DlqRequest::Settle(DlqSettleRequest {
        defect_id: defect,
        lease_token: token,
        agent: "agy".into(),
        outcome: DlqSettleOutcome::AttemptFailed {
            attempt_tree_sha: Some("4".repeat(40)),
            summary: "verification failed".into(),
        },
    }));
    assert!(
        matches!(result, Err(DlqError::Store(message)) if message.contains("orchestration row missing"))
    );
    assert_eq!(*tx.commits.lock().unwrap(), [false]);
}

#[test]
fn dlq_rejects_worker_escalation_before_the_budget_is_spent() {
    let row = fixture_defect_row(
        Uuid::from_u128(101),
        Uuid::from_u128(102),
        "claimed",
        Some("agy"),
        None,
        None,
        0,
    );
    let defect = decode_defect_row(&row).unwrap();
    let result = compute_settle_transition(
        &defect,
        &DlqSettleOutcome::EscalateBudgetSpent {
            attempt_tree_sha: Some("4".repeat(40)),
            summary: "worker claims budget exhausted".into(),
        },
    );
    assert!(matches!(result, Err(DlqError::Invalid(_))));
}

#[test]
fn unchanged_precheck_tree_queues_the_pool_notice_with_the_ledger_update() {
    let tx = Arc::new(ScriptedTx::new());
    let defect = Uuid::from_u128(110);
    let store = PgDefectDlqStore::with_transactions("mission-control", tx.clone());
    let candidate_tree = "6".repeat(40);
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![defect_row_with_progress(
        defect,
        Uuid::from_u128(111),
        "verifying_high_order",
        Some("agy"),
        None,
        None,
        1,
        5,
        1,
        Some(candidate_tree.clone()),
    )])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("last_seq", Type::INT8, &2i64),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));

    let outcome = store
        .record_precheck_failure(defect, Some(&candidate_tree))
        .unwrap();
    assert_eq!(outcome, DefectStatus::UnclaimedPool);
    let outbox = tx.outbox_parameters.lock().unwrap();
    assert_eq!(outbox.len(), 1);
    assert!(outbox[0].contains("forge.defects.rc.unclaimed"));
    assert_eq!(*tx.commits.lock().unwrap(), [true]);
    assert!(tx.replies.lock().unwrap().is_empty());
}

#[test]
fn committed_notice_claim_and_expired_recovery_use_the_same_dlq_route() {
    use forge_work::branch_guardian::dlq::{
        build_defect_notification, DefectAck, DefectConsumeOutcome, DefectConsumer,
    };

    struct RetainNotice;
    impl IoClient for RetainNotice {
        type Request = DefectAck;
        type Response = ();
        type Error = DlqError;
        fn execute(&self, _: DefectAck) -> Result<(), DlqError> {
            Ok(())
        }
    }

    let tx = Arc::new(ScriptedTx::new());
    let now_ms = 1_796_950_010_000;
    let store = PgDefectDlqStore::with_transactions_and_clock(
        "mission-control",
        tx.clone(),
        Arc::new(move || now_ms),
    );
    let defect = Uuid::from_u128(101);
    let turn = Uuid::from_u128(100);
    let notice = build_defect_notification(
        defect,
        DefectTier::Rc,
        "agy",
        &"b".repeat(40),
        &"a".repeat(40),
        "refs/heads/feature/agy",
        "rc-smoke",
        &"f".repeat(64),
        3,
    )
    .unwrap();
    let payload: Value = serde_json::from_slice(&notice.payload).unwrap();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("subject", Type::TEXT, &notice.subject),
        FixtureColumn::new("payload", Type::JSONB, &payload),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect, turn, "open", None, None, None, 0,
    )])));
    tx.push(Ok(StatementResult::Affected(1)));

    let consumer =
        DefectConsumer::new("agy", Some("homelab".into()), 300, &store, RetainNotice).unwrap();
    let notice = store
        .next_notice("homelab", "agy", &consumer.subscribed_subjects())
        .unwrap()
        .unwrap();
    let DefectConsumeOutcome::Claimed {
        task,
        acknowledgment: Ok(()),
    } = consumer.consume(&notice.subject, &notice.payload).unwrap()
    else {
        panic!("expected a claimed defect");
    };
    assert_eq!(task.defect_id, defect);
    assert_eq!(task.target_branch, "refs/heads/feature/agy");

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![fixture_defect_row(
        defect,
        turn,
        "claimed",
        Some("agy"),
        Some(task.lease_token),
        Some(ms_to_utc(now_ms - 1).unwrap()),
        0,
    )])));
    tx.push(Ok(StatementResult::Affected(1)));
    let recovered = consumer.claim_next().unwrap().unwrap();
    assert_eq!(recovered.defect_id, defect);
    assert_ne!(recovered.lease_token, task.lease_token);
    assert_eq!(recovered.lease_expires_at_unix_ms, now_ms + 300_000);
    assert!(tx.replies.lock().unwrap().is_empty());
    let sql = tx.sqls.lock().unwrap();
    assert!(sql[1].contains("forge_kernel.outbox"));
    assert!(sql[6].contains("lease_expires_at <= $5"));
}
