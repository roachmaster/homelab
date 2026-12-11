//! Offline Slice 2 P2 regression tests (Findings 5, 6, 7, 8, 10).

use super::kernel_dual_write::{on_review_renew, on_worker_renew};
use super::kernel_dual_write_tests::{
    head_row, sample_claim, sub_event_row, Handle, ScriptedDualTx,
};
use super::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::decision_requests::{ReviewDecideRequest, ReviewDecision};
use forge_work::kernel::{
    build_coding_claim_spec, build_coding_start, CodingStartSpec, KernelError, KernelStoreRequest,
    OutboxWakeup, SubEventPayload, VisibilityBoundary,
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::WorkDecisionPort;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

#[test]
fn finding5_review_repair_shares_legacy_dispatch_event_id_and_handles_child_repair_task() {
    let parent_task_id = Uuid::new_v4();
    let child_task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let feedback_id = Uuid::new_v4();
    let checkpoint_ev_id = Uuid::new_v4();
    let resumed_ev_id = Uuid::new_v4();
    let child_queued_ev_id = Uuid::new_v4();
    let ts = Utc::now();

    struct RepairScriptedTx {
        parent_task_id: Uuid,
        repair_task_id: Uuid,
        review_id: Uuid,
        attempt_id: Uuid,
        feedback_id: Uuid,
        checkpoint_ev_id: Uuid,
        resumed_ev_id: Uuid,
        child_queued_ev_id: Uuid,
        ts: DateTime<Utc>,
        recorded: Mutex<Vec<(String, Vec<String>)>>,
    }

    struct RepairHandle<'a>(&'a RepairScriptedTx);

    impl StatementClient for RepairHandle<'_> {
        fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
            let sql = stmt.sql.to_string();
            let params: Vec<String> = stmt.parameters.iter().map(|p| format!("{p:?}")).collect();
            self.0
                .recorded
                .lock()
                .unwrap()
                .push((sql.clone(), params.clone()));
            let project = "homelab".to_string();
            let none_uuid: Option<Uuid> = None;
            let none_str: Option<String> = None;
            let reply = |rows: Vec<DatabaseRow>| -> StatementResult {
                if stmt.kind == StatementKind::OptionalRow {
                    StatementResult::OptionalRow(rows.into_iter().next())
                } else {
                    StatementResult::Rows(rows)
                }
            };
            if stmt.kind == StatementKind::Execute {
                return Ok(StatementResult::Affected(1));
            }
            if sql.contains("FROM forge_agent.coding_tasks") && sql.contains("FOR UPDATE") {
                let status = "awaiting_review".to_string();
                let mode = "implement".to_string();
                let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9".to_string();
                let some_att = Some(self.0.attempt_id);
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("id", Type::UUID, &self.0.parent_task_id),
                    FixtureColumn::new("correlation_id", Type::UUID, &self.0.parent_task_id),
                    FixtureColumn::new("project_alias", Type::TEXT, &project),
                    FixtureColumn::new("base_revision", Type::TEXT, &base_rev),
                    FixtureColumn::new("mode", Type::TEXT, &mode),
                    FixtureColumn::new("status", Type::TEXT, &status),
                    FixtureColumn::new("revision", Type::INT8, &1i64),
                    FixtureColumn::new("latest_attempt_id", Type::UUID, &some_att),
                    FixtureColumn::new("plan_decision_id", Type::UUID, &none_uuid),
                    FixtureColumn::new("review_required", Type::BOOL, &true),
                    FixtureColumn::new("workflow_required", Type::BOOL, &false),
                    FixtureColumn::new("workflow_id", Type::UUID, &none_uuid),
                    FixtureColumn::new("repair_root_task_id", Type::UUID, &none_uuid),
                    FixtureColumn::new("title", Type::TEXT, &Some("Repair test".to_string())),
                ])]));
            }
            if sql.contains("FROM forge_agent.coding_control_receipts") {
                return Ok(reply(vec![]));
            }
            if sql.contains("FROM forge_agent.coding_reviews") {
                let status = "awaiting_review".to_string();
                let findings = json!([]);
                let verified_ids = json!([]);
                let verification = json!({});
                let candidate = Some("c885d26dcf16cf59aa7bf14229971d537f5a09c9".to_string());
                let manifest = Some("m".repeat(64));
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("review_id", Type::UUID, &self.0.review_id),
                    FixtureColumn::new("attempt_id", Type::UUID, &self.0.attempt_id),
                    FixtureColumn::new("plan_decision_id", Type::UUID, &none_uuid),
                    FixtureColumn::new("status", Type::TEXT, &status),
                    FixtureColumn::new("findings", Type::JSONB, &findings),
                    FixtureColumn::new("verified_finding_ids", Type::JSONB, &verified_ids),
                    FixtureColumn::new("verification", Type::JSONB, &verification),
                    FixtureColumn::new("candidate_commit", Type::TEXT, &candidate),
                    FixtureColumn::new("gate_manifest_sha256", Type::TEXT, &manifest),
                    FixtureColumn::new("summary", Type::TEXT, &none_str),
                    FixtureColumn::new("reason", Type::TEXT, &none_str),
                    FixtureColumn::new("phase", Type::TEXT, &"local".to_string()),
                ])]));
            }
            if sql.contains("FROM forge_agent.coding_attempts") {
                let phase = "stopped".to_string();
                let pub_at = Some(self.0.ts);
                let sha = Some("a".repeat(64));
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("phase", Type::TEXT, &phase),
                    FixtureColumn::new("reservation_active", Type::BOOL, &false),
                    FixtureColumn::new("published_at", Type::TIMESTAMPTZ, &pub_at),
                    FixtureColumn::new("result_sha256", Type::TEXT, &sha),
                ])]));
            }
            if sql.contains("FROM forge_agent.coding_publications") {
                return Ok(reply(vec![]));
            }
            if sql.contains("FROM forge_agent.coding_tasks") && sql.contains("pinned_recipe") {
                let recipe = json!({"mode": "implement"});
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "pinned_recipe",
                    Type::JSONB,
                    &recipe,
                )])]));
            }
            if sql.contains("coding_make_feedback") {
                let fid = Some(self.0.feedback_id.to_string());
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "feedback_id",
                    Type::TEXT,
                    &fid,
                )])]));
            }
            if sql.contains("coding_schedule_repair") {
                let rtid = Some(self.0.repair_task_id.to_string());
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "repair_task_id",
                    Type::TEXT,
                    &rtid,
                )])]));
            }
            if sql.contains("SELECT revision FROM forge_agent.coding_tasks")
                || sql.contains("UPDATE forge_agent.coding_tasks SET revision=revision+1")
            {
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "revision",
                    Type::INT8,
                    &2i64,
                )])]));
            }
            if sql.contains("LEFT JOIN forge_agent.coding_workflows") {
                let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9".to_string();
                let mode = "implement".to_string();
                let prof = "codex".to_string();
                let dig = "a".repeat(64);
                let st = "queued".to_string();
                let title = "Repair test".to_string();
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("id", Type::UUID, &self.0.parent_task_id),
                    FixtureColumn::new("correlation_id", Type::UUID, &self.0.parent_task_id),
                    FixtureColumn::new("project_alias", Type::TEXT, &project),
                    FixtureColumn::new("base_revision", Type::TEXT, &base_rev),
                    FixtureColumn::new("mode", Type::TEXT, &mode),
                    FixtureColumn::new("agent_profile", Type::TEXT, &prof),
                    FixtureColumn::new("recipe_digest", Type::TEXT, &dig),
                    FixtureColumn::new("status", Type::TEXT, &st),
                    FixtureColumn::new("revision", Type::INT8, &2i64),
                    FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &self.0.ts),
                    FixtureColumn::new("title", Type::TEXT, &title),
                    FixtureColumn::new("workflow_required", Type::BOOL, &false),
                    FixtureColumn::new("workflow_phase", Type::TEXT, &none_str),
                ])]));
            }
            if sql.contains("FROM forge_agent.coding_events") {
                let ev = if sql.contains("event_kind = 'resumed'") {
                    self.0.resumed_ev_id
                } else if sql.contains("event_kind = 'queued'") {
                    self.0.child_queued_ev_id
                } else {
                    self.0.checkpoint_ev_id
                };
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "event_id",
                    Type::UUID,
                    &ev,
                )])]));
            }
            if sql.contains("FROM forge_kernel.orchestrations") {
                if params
                    .iter()
                    .any(|p| p.contains(&self.0.parent_task_id.to_string()))
                {
                    return Ok(reply(vec![head_row(
                        self.0.parent_task_id,
                        "blocked",
                        None,
                        None,
                        None,
                        self.0.ts,
                    )]));
                }
                return Ok(reply(vec![]));
            }
            if sql.contains("FROM forge_kernel.sub_events") {
                return Ok(reply(vec![]));
            }
            Ok(reply(vec![]))
        }
    }

    impl TransactionClient for RepairScriptedTx {
        fn execute(
            &self,
            _mode: TransactionMode,
            body: &mut TransactionBody<'_>,
        ) -> Result<(), AdapterError> {
            let mut h = RepairHandle(self);
            let mut tx = Tx::new(&mut h);
            body(&mut tx)
        }
    }

    let make_req = |key: &str| ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: parent_task_id,
        expected_revision: 1,
        review_id,
        decision: ReviewDecision::Repair,
        agent_profile: Some("codex".into()),
        note: "Fix findings".into(),
        idempotency_key: key.into(),
        findings: json!([{"finding_id": "f1", "status": "open", "summary": "bug"}]),
        verified_finding_ids: vec![],
        recipe_digest: Some("a".repeat(64)),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
    };

    // Case A: In-place repair -> kernel outbox uses legacy 'resumed' event_id, NOT checkpoint_ev_id.
    let tx_inplace = Arc::new(RepairScriptedTx {
        parent_task_id,
        repair_task_id: parent_task_id,
        review_id,
        attempt_id,
        feedback_id,
        checkpoint_ev_id,
        resumed_ev_id,
        child_queued_ev_id,
        ts,
        recorded: Mutex::new(Vec::new()),
    });
    let store_inplace = PgWorkStore::new(
        tx_inplace.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_kernel_dual_write(true);
    store_inplace
        .review_decide(&make_req("repair-inplace"))
        .unwrap();
    let rec_a = tx_inplace.recorded.lock().unwrap();
    let outbox_a = rec_a
        .iter()
        .find(|(sql, _)| sql.contains("INSERT INTO forge_kernel.outbox"))
        .expect("in-place repair must insert kernel outbox wakeup");
    assert!(
        outbox_a
            .1
            .iter()
            .any(|p| p.contains(&resumed_ev_id.to_string())),
        "in-place repair kernel outbox must use legacy resumed event_id ({resumed_ev_id}), not checkpoint ({checkpoint_ev_id}); params={:?}",
        outbox_a.1
    );

    // Case B: New-workspace child repair -> kernel outbox targets child_task_id + child_queued_ev_id.
    let tx_child = Arc::new(RepairScriptedTx {
        parent_task_id,
        repair_task_id: child_task_id,
        review_id,
        attempt_id,
        feedback_id,
        checkpoint_ev_id,
        resumed_ev_id,
        child_queued_ev_id,
        ts,
        recorded: Mutex::new(Vec::new()),
    });
    let store_child = PgWorkStore::new(
        tx_child.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_kernel_dual_write(true);
    store_child
        .review_decide(&make_req("repair-child"))
        .unwrap();
    let rec_b = tx_child.recorded.lock().unwrap();
    let outbox_b = rec_b
        .iter()
        .find(|(sql, _)| sql.contains("INSERT INTO forge_kernel.outbox"))
        .expect("child repair must insert kernel outbox wakeup");
    assert!(
        outbox_b
            .1
            .iter()
            .any(|p| p.contains(&child_task_id.to_string()))
            && outbox_b
                .1
                .iter()
                .any(|p| p.contains(&child_queued_ev_id.to_string())),
        "child repair kernel outbox must target child_task_id ({child_task_id}) and child queued event_id ({child_queued_ev_id}); params={:?}",
        outbox_b.1
    );
}

#[test]
fn finding6_pg_renew_lease_is_monotonic_wall_clock_fenced_and_worker_and_review_renew_reject_divergence(
) {
    let client = Arc::new(ScriptedDualTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        client.clone(),
    );
    let task_id = Uuid::new_v4();
    let tok = Uuid::new_v4();
    let ts = Utc::now();
    client.push(Ok(StatementResult::Affected(1))); // set_config
    client.push(Ok(StatementResult::Rows(vec![])));
    store
        .execute(KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: tok,
            lease_ttl_secs: 60,
            now_unix_ms: ts.timestamp_millis(),
        })
        .unwrap();
    let sql = client.sqls.lock().unwrap()[1].clone();
    assert!(
        sql.contains("GREATEST(lease_expires_at") && sql.contains("clock_timestamp()"),
        "RenewLease SQL must be monotonic and wall-clock fenced, got: {sql}"
    );

    // Diverged kernel head during on_worker_renew (different active lease_token) must NOT silently succeed.
    let client2 = Arc::new(ScriptedDualTx::new());
    let claim = sample_claim(
        task_id,
        Uuid::new_v4(),
        tok,
        (ts + chrono::Duration::seconds(15)).to_rfc3339(),
    );
    let other_tok = Uuid::new_v4();
    client2.push(Ok(StatementResult::Affected(1))); // RenewLease set_config
    client2.push(Ok(StatementResult::Rows(vec![]))); // RenewLease -> empty
    client2.push(Ok(StatementResult::Affected(1))); // load_head_in_tx set_config
    client2.push(Ok(StatementResult::Rows(vec![head_row(
        task_id,
        "leased",
        Some("coding.codex"),
        Some(other_tok),
        Some(ts + chrono::Duration::seconds(60)),
        ts,
    )])));
    {
        let mut h = Handle(&client2);
        let mut tx = Tx::new(&mut h);
        let res = on_worker_renew(
            &mut tx,
            true,
            "leo",
            &claim,
            None,
            ts + chrono::Duration::seconds(60),
        );
        assert!(
            res.is_err(),
            "on_worker_renew must not silently succeed when kernel head holds a different lease token"
        );
    }

    // Expired kernel head with the SAME lease_token during on_worker_renew must also fail closed.
    let client2b = Arc::new(ScriptedDualTx::new());
    client2b.push(Ok(StatementResult::Affected(1))); // RenewLease set_config
    client2b.push(Ok(StatementResult::Rows(vec![]))); // RenewLease -> empty (expired)
    client2b.push(Ok(StatementResult::Affected(1))); // load_head_in_tx set_config
    client2b.push(Ok(StatementResult::Rows(vec![head_row(
        task_id,
        "leased",
        Some("coding.codex"),
        Some(tok),
        Some(ts - chrono::Duration::seconds(30)),
        ts - chrono::Duration::seconds(90),
    )])));
    {
        let mut h = Handle(&client2b);
        let mut tx = Tx::new(&mut h);
        let res = on_worker_renew(
            &mut tx,
            true,
            "leo",
            &claim,
            None,
            ts + chrono::Duration::seconds(60),
        );
        assert!(
            res.is_err(),
            "on_worker_renew must fail closed when kernel lease with same token is already expired"
        );
    }

    // Diverged review head during on_review_renew must also fail closed.
    let client3 = Arc::new(ScriptedDualTx::new());
    let review_id = Uuid::new_v4();
    let job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "lease_token": tok.to_string(),
        "project_alias": "homelab",
        "phase": "local"
    });
    client3.push(Ok(StatementResult::Affected(1))); // RenewLease set_config
    client3.push(Ok(StatementResult::Rows(vec![]))); // RenewLease -> empty
    client3.push(Ok(StatementResult::Affected(1))); // load_head_in_tx set_config
    client3.push(Ok(StatementResult::Rows(vec![head_row(
        review_id,
        "leased",
        Some("review.verify"),
        Some(other_tok),
        Some(ts + chrono::Duration::seconds(60)),
        ts,
    )])));
    {
        let mut h = Handle(&client3);
        let mut tx = Tx::new(&mut h);
        let res = on_review_renew(
            &mut tx,
            true,
            "leo",
            review_id,
            tok,
            &job,
            ts + chrono::Duration::seconds(60),
            None,
        );
        assert!(
            res.is_err(),
            "on_review_renew must not silently succeed when review head holds a different lease token"
        );
    }
}

#[test]
fn finding7_pg_claim_by_id_rejects_superseded_claim_replay_after_takeover() {
    let client = Arc::new(ScriptedDualTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        client.clone(),
    );
    let task_id = Uuid::new_v4();
    let att1 = Uuid::new_v4();
    let tok1 = Uuid::new_v4();
    let tok2 = Uuid::new_v4();
    let ts = Utc::now();
    let old_claim_ev = SubEventPayload::StageLeased {
        stage: "implement".into(),
        queue: "coding.codex".into(),
        holder: "worker-1".into(),
        lease_token: tok1,
        lease_ttl_secs: 60,
    };

    client.push(Ok(StatementResult::Affected(1))); // set_config
                                                   // Locked head now belongs to successor worker with tok2!
    client.push(Ok(StatementResult::Rows(vec![head_row(
        task_id,
        "leased",
        Some("coding.codex"),
        Some(tok2),
        Some(ts + chrono::Duration::seconds(60)),
        ts,
    )])));
    // Idempotency lookup finds worker-1's historical claim event.
    client.push(Ok(StatementResult::Rows(vec![sub_event_row(
        task_id,
        2,
        att1,
        &format!("claim:{att1}"),
        &old_claim_ev,
        ts - chrono::Duration::seconds(120),
    )])));

    let spec1 = build_coding_claim_spec("codex", "worker-1", att1, tok1, 60, ts.timestamp_millis());
    let res = store.execute(KernelStoreRequest::ClaimById {
        correlation_id: task_id,
        spec: spec1,
    });
    assert!(
        matches!(res, Err(KernelError::Conflict(_))),
        "ClaimById replay after successor takeover must return Conflict, got {res:?}"
    );
}

#[test]
fn finding8_pg_kernel_store_rejects_invalid_outbox_wakeup_and_relay_isolates_kernel_errors() {
    let client = Arc::new(ScriptedDualTx::new());
    let store = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        client.clone(),
    );
    let task_id = Uuid::new_v4();
    let (start_cmd, _, _) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: Uuid::new_v4(),
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        title: "Bad wakeup pg".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-f8-pg".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    let bad_wakeup = OutboxWakeup {
        stream_name: "FORGE_TASKS".into(),
        subject: "forge.tasks.dispatch.codex".into(),
        payload: json!({"bad": true}),
    };
    let res = store.execute(KernelStoreRequest::Start {
        command: start_cmd,
        artifact: None,
        wakeup: Some(bad_wakeup),
        now_unix_ms: Utc::now().timestamp_millis(),
    });
    assert!(
        matches!(res, Err(KernelError::Validation(_))),
        "PgKernelStore must reject incompatible outbox wakeup before SQL, got {res:?}"
    );
    assert!(
        client.sqls.lock().unwrap().is_empty(),
        "invalid wakeup must be rejected before opening a SQL transaction"
    );

    // forge-event-relay binary must isolate kernel_relay from legacy relay error chain.
    let relay_src = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/bin/forge-event-relay.rs"),
    )
    .unwrap();
    assert!(
        !relay_src.contains("let kernel_published = kernel_relay.run_once(BATCH)?;"),
        "forge-event-relay must not short-circuit legacy relay behind kernel_relay?"
    );
}

#[test]
fn finding10_rollout_verification_requires_migration_0083_and_does_not_skip_when_absent() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let rollout_rs = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/schema_rollout.rs"),
    )
    .unwrap();
    let verify_sql = std::fs::read_to_string(
        repo_root.join("src/resources/deploy/mission-control/sql/management/verify.sql"),
    )
    .unwrap();
    let verify_kernel_sql =
        std::fs::read_to_string(repo_root.join(
            "src/resources/deploy/mission-control/sql/management/verify-fsm-event-kernel.sql",
        ))
        .unwrap();

    assert!(
        !rollout_rs.contains(">=82") && rollout_rs.contains("fsm_event_kernel"),
        "schema_rollout.rs must require migration 0083+ instead of stopping at >= 82"
    );
    assert!(
        verify_sql.contains("version = 82 AND name = 'drop_stale_tables'")
            && verify_sql.contains("version = 83 AND name = 'fsm_event_kernel'"),
        "verify.sql must keep M82 check and require named M83 entry"
    );
    assert!(
        !verify_kernel_sql.contains(
            "IF NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = 83) THEN\n        RETURN;"
        ),
        "verify-fsm-event-kernel.sql must not silently skip when migration 83 is absent"
    );
}
