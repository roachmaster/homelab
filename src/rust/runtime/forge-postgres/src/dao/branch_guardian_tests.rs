//! Scripted-transaction unit tests for `PgGuardianStore` covering RLS binding,
//! claim/settle/excise/defect/outbox SQL ordering, and same-transaction rollback.

use super::*;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::{
    Decision, GateFailure, Notification, StoreRequest, StoreResponse,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
    commits: Mutex<usize>,
    rollbacks: Mutex<usize>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            commits: Mutex::new(0),
            rollbacks: Mutex::new(0),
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
            .unwrap_or_else(|| panic!("unexpected SQL statement: {}", stmt.sql))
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
                *self.commits.lock().unwrap() += 1;
                Ok(())
            }
            Err(err) => {
                *self.rollbacks.lock().unwrap() += 1;
                Err(err)
            }
        }
    }
}

fn anchor_row(tier: &str, ref_name: &str, oid: &str, tree: &str, epoch: i64) -> DatabaseRow {
    let t = tier.to_owned();
    let r = ref_name.to_owned();
    let o = oid.to_owned();
    let tr = tree.to_owned();
    let none_turn: Option<Uuid> = None;
    let none_cand: Option<String> = None;
    let action = "initialized".to_owned();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("branch_tier", Type::TEXT, &t),
        FixtureColumn::new("ref_name", Type::TEXT, &r),
        FixtureColumn::new("healthy_oid", Type::TEXT, &o),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &tr),
        FixtureColumn::new("anchor_epoch", Type::INT8, &epoch),
        FixtureColumn::new("active_turn_id", Type::UUID, &none_turn),
        FixtureColumn::new("active_candidate_oid", Type::TEXT, &none_cand),
        FixtureColumn::new("last_action", Type::TEXT, &action),
    ])
}

#[test]
fn main_claim_and_promote_settle_commit_anchor_event_and_outbox_atomically() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let healthy_oid = "a".repeat(40);
    let healthy_tree = "1".repeat(40);
    let cand_oid = "b".repeat(40);
    let cand_tree = "2".repeat(40);
    let event = BranchPublished {
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: healthy_oid.clone(),
        after_oid: cand_oid.clone(),
    };

    // Claim: RLS -> lock branch_anchors -> lookup open defect (empty) ->
    //        insert orchestrations -> insert sub_events -> update branch_anchors
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &healthy_oid,
        &healthy_tree,
        1,
    )])));
    tx.push(Ok(StatementResult::Rows(Vec::new())));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));

    let StoreResponse::Claimed(turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: event.clone(),
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(turn.author, "agy");
    assert_eq!(
        turn.source_branch.as_deref(),
        Some("refs/heads/feature/agy")
    );
    assert_eq!(turn.healthy.oid, healthy_oid);
    assert!(turn.open_defect.is_none());

    let claim_sqls = tx.take_sqls();
    assert!(claim_sqls[0].contains("set_config('forge.kernel_owner'"));
    assert!(claim_sqls[1].contains("FROM forge_kernel.branch_anchors"));
    assert!(claim_sqls[1].contains("FOR UPDATE"));
    assert!(claim_sqls[2].contains("FROM forge_kernel.branch_defects"));
    assert!(claim_sqls[3].contains("INSERT INTO forge_kernel.orchestrations"));
    assert!(claim_sqls[4].contains("INSERT INTO forge_kernel.sub_events"));
    assert!(claim_sqls[5].contains("UPDATE forge_kernel.branch_anchors"));

    // Settle Promoted with workspace wake notification in one transaction.
    let last_seq = 1i64;
    let tier_opt = Some("main".to_owned());
    let orch_row = DatabaseRow::fixture(vec![
        FixtureColumn::new("last_seq", Type::INT8, &last_seq),
        FixtureColumn::new("tier", Type::TEXT, &tier_opt),
    ]);
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![orch_row]))); // lock orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // advance branch_anchors
    tx.push(Ok(StatementResult::Affected(1))); // update orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // insert terminal sub_event
    tx.push(Ok(StatementResult::Affected(1))); // insert outbox

    let notice = Notification {
        stream: "FORGE_WORKSPACES",
        subject: "forge.workspaces.wake".into(),
        payload: br#"{"kind":"workspace_wake","project":"homelab"}"#.to_vec(),
    };
    let resp = store
        .execute(StoreRequest::Settle {
            turn,
            event,
            decision: Decision::Promoted(Revision {
                oid: cand_oid,
                tree: cand_tree,
            }),
            notifications: vec![notice],
        })
        .unwrap();
    assert_eq!(resp, StoreResponse::Settled);
    assert_eq!(*tx.commits.lock().unwrap(), 2);
    assert_eq!(*tx.rollbacks.lock().unwrap(), 0);
    let settle_sqls = tx.take_sqls();
    assert!(settle_sqls[0].contains("set_config('forge.kernel_owner'"));
    assert!(settle_sqls[2].contains("UPDATE forge_kernel.branch_anchors"));
    assert!(settle_sqls[3].contains("UPDATE forge_kernel.orchestrations"));
    assert!(settle_sqls[4].contains("INSERT INTO forge_kernel.sub_events"));
    assert!(settle_sqls[5].contains("INSERT INTO forge_kernel.outbox"));
}

#[test]
fn rc_quarantine_settle_writes_branch_defects_and_dual_outbox_or_rolls_back_on_failure() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let healthy = Revision {
        oid: "a".repeat(40),
        tree: "1".repeat(40),
    };
    let turn = Turn {
        id: Uuid::new_v4(),
        healthy: healthy.clone(),
        author: "codex".into(),
        source_branch: Some("refs/heads/feature/codex".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let event = BranchPublished {
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: healthy.oid.clone(),
        after_oid: "b".repeat(40),
    };
    let failure = GateFailure {
        repro_target: "rc-smoke".into(),
        summary: "order-3 browser e2e failed".into(),
        artifact_sha256: "f".repeat(64),
    };

    let make_orch_row = || {
        let last_seq = 1i64;
        let tier_opt = Some("rc".to_owned());
        DatabaseRow::fixture(vec![
            FixtureColumn::new("last_seq", Type::INT8, &last_seq),
            FixtureColumn::new("tier", Type::TEXT, &tier_opt),
        ])
    };
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![make_orch_row()]))); // lock orch
    tx.push(Ok(StatementResult::Affected(1))); // rewind anchor
    tx.push(Ok(StatementResult::Affected(1))); // insert branch_defects
    tx.push(Ok(StatementResult::Affected(1))); // update orch
    tx.push(Ok(StatementResult::Affected(1))); // insert terminal sub_event
    tx.push(Ok(StatementResult::Affected(1))); // outbox #1 (FORGE_DEFECTS)
    tx.push(Ok(StatementResult::Affected(1))); // outbox #2 (FORGE_GUARDIANS excise)

    let notices = vec![
        Notification {
            stream: "FORGE_DEFECTS",
            subject: "forge.defects.rc.codex".into(),
            payload: br#"{"defect_id":"00000000-0000-0000-0000-000000000001"}"#.to_vec(),
        },
        Notification {
            stream: "FORGE_GUARDIANS",
            subject: "forge.guardian.main.excise".into(),
            payload: br#"{"culprit_oid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#.to_vec(),
        },
    ];
    let resp = store
        .execute(StoreRequest::Settle {
            turn: turn.clone(),
            event: event.clone(),
            decision: Decision::Quarantined {
                restored: healthy.clone(),
                failure: failure.clone(),
            },
            notifications: notices.clone(),
        })
        .unwrap();
    assert_eq!(resp, StoreResponse::Settled);
    let sqls = tx.take_sqls();
    assert!(sqls
        .iter()
        .any(|s| s.contains("INSERT INTO forge_kernel.branch_defects")));
    assert_eq!(
        sqls.iter()
            .filter(|s| s.contains("INSERT INTO forge_kernel.outbox"))
            .count(),
        2
    );

    // Outbox failure rolls back the entire transaction cleanly.
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![make_orch_row()])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("disk full".into())));

    let err = store
        .execute(StoreRequest::Settle {
            turn,
            event,
            decision: Decision::Quarantined {
                restored: healthy,
                failure,
            },
            notifications: notices,
        })
        .unwrap_err();
    assert_eq!(err, GuardianError::Port);
    assert_eq!(*tx.rollbacks.lock().unwrap(), 1);
}
