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
    Decision, ExciseNotice, GateFailure, Notification, StoreRequest, StoreResponse,
};
use forge_work::event_delivery::{
    BranchDefectNotice, DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSql, Type};

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
    outbox_events: Mutex<Vec<DeliveryEvent>>,
    commits: Mutex<usize>,
    rollbacks: Mutex<usize>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            outbox_events: Mutex::new(Vec::new()),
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
        if stmt.sql.contains("INSERT INTO forge_kernel.outbox") {
            let mut buffer = bytes::BytesMut::new();
            let parameter = |index: usize, ty: &Type, buffer: &mut bytes::BytesMut| {
                buffer.clear();
                stmt.parameters[index].to_sql_checked(ty, buffer).unwrap();
            };
            parameter(2, &Type::UUID, &mut buffer);
            let sub_event_id = Uuid::from_sql(&Type::UUID, &buffer).unwrap();
            parameter(5, &Type::JSONB, &mut buffer);
            let payload = serde_json::Value::from_sql(&Type::JSONB, &buffer).unwrap();
            let event =
                DeliveryEvent::from_payload(&serde_json::to_vec(&payload).unwrap()).unwrap();
            assert_eq!(event.event_id, sub_event_id);
            parameter(3, &Type::TEXT, &mut buffer);
            assert_eq!(
                event.stream(),
                String::from_sql(&Type::TEXT, &buffer).unwrap()
            );
            parameter(4, &Type::TEXT, &mut buffer);
            assert_eq!(
                event.subject(),
                String::from_sql(&Type::TEXT, &buffer).unwrap()
            );
            self.0.outbox_events.lock().unwrap().push(event);
        }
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

fn notice(kind: DeliveryKind) -> Notification {
    let event = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: Uuid::new_v4(),
        kind,
    };
    Notification {
        stream: event.stream(),
        subject: event.subject(),
        payload: event.to_payload().unwrap(),
    }
}

#[test]
fn baseline_promotion_uses_the_supplied_current_anchor_and_is_idempotent() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let tree = "d".repeat(40);
    let first = "a".repeat(40);
    let second = "b".repeat(40);
    for (oid, inserted) in [(&first, 1), (&first, 0), (&second, 1)] {
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Rows(vec![anchor_row(
            "rc",
            "refs/heads/rc",
            oid,
            &tree,
            1,
        )])));
        tx.push(Ok(StatementResult::Affected(inserted)));
        if inserted == 1 {
            tx.push(Ok(StatementResult::Affected(1)));
        }
        store
            .seed_baseline_promotion(BranchGuardianConfig::Rc, oid)
            .unwrap();
        let sqls = tx.take_sqls();
        assert!(sqls[1].contains("healthy_oid = $4 FOR UPDATE"));
        assert!(sqls[2].contains("ON CONFLICT (correlation_id) DO NOTHING"));
        assert!(sqls[2].contains("'promoted'"));
        assert_eq!(sqls.len(), 3 + inserted as usize);
    }

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store.seed_baseline_promotion(BranchGuardianConfig::Rc, &"e".repeat(40)),
        Err(GuardianError::InvalidEvent),
    );
    assert_eq!(tx.take_sqls().len(), 2);
    assert_eq!(*tx.commits.lock().unwrap(), 3);
    assert_eq!(*tx.rollbacks.lock().unwrap(), 1);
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

    let notice = notice(DeliveryKind::WorkspaceWake {
        project: "homelab".into(),
    });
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
    tx.push(Ok(StatementResult::Affected(1))); // insert stage sub_event
    tx.push(Ok(StatementResult::Affected(1))); // insert terminal sub_event
    tx.push(Ok(StatementResult::Affected(1))); // outbox #1 (FORGE_DEFECTS)
    tx.push(Ok(StatementResult::Affected(1))); // outbox #2 (FORGE_GUARDIANS excise)

    let defect_id = Uuid::new_v5(&turn.id, b"branch_defect");
    let notices = vec![
        notice(DeliveryKind::BranchDefectNotice(BranchDefectNotice {
            tier: "rc".into(),
            target: turn.author.clone(),
            defect_id,
            culprit_oid: event.after_oid.clone(),
            candidate_oid: None,
            candidate_tree_sha: None,
            healthy_anchor_oid: healthy.oid.clone(),
            source_branch: turn.source_branch.clone().unwrap(),
            repro_target: failure.repro_target.clone(),
            failure_artifact_sha256: failure.artifact_sha256.clone(),
            repair_attempts: None,
            attempt_remaining: 3,
            status: None,
        })),
        notice(DeliveryKind::GuardianMainExcise(ExciseNotice {
            defect_id,
            culprit_oid: event.after_oid.clone(),
            rc_healthy_oid: healthy.oid.clone(),
            rc_healthy_tree_sha: healthy.tree.clone(),
            author_agent: turn.author.clone(),
        })),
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

    {
        let events = tx.outbox_events.lock().unwrap();
        let [defect, excise] = events.as_slice() else {
            panic!("expected two decodable outbox deliveries");
        };
        assert!(matches!(defect.kind, DeliveryKind::BranchDefectNotice(_)));
        assert!(matches!(excise.kind, DeliveryKind::GuardianMainExcise(_)));
        assert_ne!(defect.event_id, excise.event_id);
    }

    // Outbox failure rolls back the entire transaction cleanly.
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![make_orch_row()])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event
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

#[test]
fn baseline_promotion_supplies_release_provenance_in_postgres() {
    use crate::pg_fixture::{pg16_available, DisposablePostgresCluster};

    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let store = PgGuardianStore::new(
        PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("mission-control")
        },
        "homelab",
    );
    let baseline = Revision {
        oid: "a".repeat(40),
        tree: "b".repeat(40),
    };
    store
        .initialize_anchor(BranchGuardianConfig::Rc, &baseline)
        .unwrap();
    store
        .initialize_anchor(BranchGuardianConfig::Release, &baseline)
        .unwrap();

    let wrong_oid = "c".repeat(40);
    assert_eq!(
        store.seed_baseline_promotion(BranchGuardianConfig::Rc, &wrong_oid),
        Err(GuardianError::InvalidEvent),
    );
    for _ in 0..2 {
        store
            .seed_baseline_promotion(BranchGuardianConfig::Rc, &baseline.oid)
            .unwrap();
    }
    let event = BranchPublished {
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/rc".into(),
        before_oid: wrong_oid,
        after_oid: baseline.oid.clone(),
    };
    let StoreResponse::Claimed(turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Release,
            event,
        })
        .unwrap()
    else {
        panic!("expected a release claim");
    };
    let receipt = turn.qualified.unwrap();
    assert_eq!(receipt.candidate, baseline);
}

#[test]
fn feature_merge_block_inserts_once_and_reconciles_an_identical_delivery() {
    use forge_work::branch_guardian::feature_merge::TransitionBlockDecision;
    use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};

    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: "1".repeat(40),
        },
        work_item_id: Uuid::new_v4(),
        pr_number: 13,
        candidate_tree_sha: "2".repeat(40),
        unit_test_run: StageOneArtifactRef {
            locator: "unit/13".into(),
            sha256: "1".repeat(64),
        },
        component_test_report: StageOneArtifactRef {
            locator: "component/13".into(),
            sha256: "2".repeat(64),
        },
    };
    let event_id = Uuid::new_v4();
    for resolution in [
        "Supply the missing artifact from the prescribed verifier.",
        "Resolve the failing suite and supply passing evidence for this tree.",
    ] {
        let block = TransitionBlockDecision {
            transition: "feature-to-main",
            rule_id: "stage1.unit-test-run",
            policy_version: "stage1-1".into(),
            evidence_ref: ready.unit_test_run.locator.clone(),
            resolution,
        };
        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(1)));
        store
            .record_feature_merge_block(event_id, &ready, &block)
            .unwrap();
        let statements = tx.take_sqls();
        assert_eq!(statements.len(), 2);
        assert!(statements[1].contains("INSERT INTO forge_kernel.transition_block_decisions"));
        assert!(statements[1].contains("candidate_commit_oid = $12"));
        assert!(statements[1].contains("candidate_tree_sha = $13"));

        tx.push(Ok(StatementResult::Affected(1)));
        tx.push(Ok(StatementResult::Affected(0)));
        tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
            FixtureColumn::new("decision_id", Type::UUID, &event_id),
        ])])));
        store
            .record_feature_merge_block(event_id, &ready, &block)
            .unwrap();
        assert!(tx.take_sqls()[2].contains("SELECT decision_id"));
    }
    assert_eq!(*tx.commits.lock().unwrap(), 4);
}
