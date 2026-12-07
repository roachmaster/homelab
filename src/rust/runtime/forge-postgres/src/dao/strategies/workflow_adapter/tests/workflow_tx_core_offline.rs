//! Offline ScriptedSessionProvider tests for PgWorkflowTxFactory and WorkflowTx
//! core / mutation / transition / dispatcher methods.

use super::PgWorkflowTxFactory;
use crate::boot::memory::{
    test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use crate::work_store::PgWorkStore;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::retry_events::RetryScope;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::workflow_transition::WorkflowTransition;
use forge_work::workflow_tx::{BusyCheck, WorkflowTxFactory};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(super) fn register_workflow_dispatcher(sessions: &ScriptedSessionProvider, uid: Uuid) {
    let artifact_content = "artifact-body";
    let artifact_digest = sha256_hex(artifact_content.as_bytes());
    let sample_doc = json!({
        "workflow_id": uid.to_string(),
        "action_id": uid.to_string(),
        "workflow_review_id": uid.to_string(),
        "review_id": uid.to_string(),
        "task_id": uid.to_string(),
        "id": uid.to_string(),
        "root_task_id": uid.to_string(),
        "source_task_id": uid.to_string(),
        "attempt_id": uid.to_string(),
        "receipt_id": uid.to_string(),
        "decision_id": uid.to_string(),
        "project_alias": "homelab",
        "owner_id": "codex",
        "revision": 2,
        "status": "queued",
        "kind": "decide",
        "intent": {"step": "ok"},
        "result": {"ok": true},
        "finish_receipt": {"receipt": {"retained_sources": [{"id": 1}]}},
        "payload": {"stage": "check"},
        "used": 1,
        "snapshot": {
            "author_profile": "codex",
            "reviewer_profile": "codex",
            "max_plan_revisions": 5,
            "max_code_revisions": 5,
            "repair_policy": {"max_rounds": 20, "max_infrastructure_retries": 20}
        },
        "content": artifact_content,
        "phase": "stopped",
        "reservation_active": false,
        "lease_expires_at": Value::Null,
        "result_byte_count": artifact_content.len() as i64,
        "result_sha256": artifact_digest,
        "n": 2,
    });
    let ts_str = "2026-12-05T12:00:00Z".to_string();

    sessions.on_sql_fn("", move |stmt| {
        use crate::io_client::{StatementKind, StatementResult};
        let sql = stmt.sql;
        let ret = |row: FixtureRow| -> Result<StatementResult, crate::AdapterError> {
            match stmt.kind {
                StatementKind::Rows => Ok(StatementResult::Rows(vec![row.build()])),
                StatementKind::OptionalRow => Ok(StatementResult::OptionalRow(Some(row.build()))),
                StatementKind::Execute => Ok(StatementResult::Affected(1)),
            }
        };
        if stmt.kind == StatementKind::Execute {
            return Ok(StatementResult::Affected(1));
        }
        if sql.starts_with("SELECT to_jsonb") || sql.starts_with("WITH u AS") {
            return ret(FixtureRow::new().json("j", sample_doc.clone()));
        }
        if sql.contains("SELECT r.source_task_id,w.root_task_id") {
            return ret(FixtureRow::new()
                .uuid("source_task_id", uid)
                .uuid("root_task_id", uid));
        }
        if sql.contains("SELECT status,lease_token,lease_expires_at>clock_timestamp()") {
            return ret(FixtureRow::new()
                .text("status", "leased")
                .opt_uuid("lease_token", Some(uid))
                .bool("valid", true));
        }
        if sql.contains("SELECT enabled,phase FROM forge_agent.coding_workflows") {
            return ret(FixtureRow::new()
                .bool("enabled", true)
                .text("phase", "implement"));
        }
        if sql.contains("to_regprocedure")
            || sql.contains("has_function_privilege")
            || sql.contains("AS valid")
            || sql.contains("AS available")
            || sql.contains("AS busy")
            || sql.contains("AS writer")
            || sql.contains("AS live")
            || sql.contains("AS by_person")
            || sql.contains("AS by_operator")
            || sql.contains("AS ready")
            || sql.contains("AS active")
            || sql.contains("AS blocked")
            || sql.contains("AS cancelled")
            || sql.contains("AS present")
            || sql.contains("AS allowed")
            || sql.contains("AS open")
            || sql.contains("AS newer")
            || sql.contains("AS x")
            || sql.contains("EXISTS(")
            || sql.contains("SELECT EXISTS")
        {
            return ret(FixtureRow::new().bool("b", true));
        }
        if sql.contains("SELECT max(review_no)") || sql.contains("retry_event_resolve_open_scope") {
            return ret(FixtureRow::new().i32("n", 2));
        }
        if sql.contains("SELECT count(") || sql.contains("RETURNING revision") {
            return ret(FixtureRow::new().i64("n", 3));
        }
        if sql.contains("WHERE workflow_id=$1 AND kind=$2 AND status='completed'")
            || sql.contains("SELECT q.review_id")
            || sql.contains("SELECT action_id")
            || sql.contains("RETURNING workflow_review_id")
            || sql.contains("RETURNING action_id")
            || sql.contains("RETURNING root_task_id")
            || sql.contains("RETURNING review_id")
            || sql.contains("SELECT attempt_id")
            || sql.contains("SELECT a.attempt_id")
            || sql.contains("SELECT event_id")
            || sql.contains("SELECT root_task_id")
            || sql.contains("SELECT workflow_id")
            || sql.contains("coding_make_feedback")
        {
            return ret(FixtureRow::new().uuid("u", uid));
        }
        if sql.contains("AS floor")
            || sql.contains("SELECT workspace_digest")
            || sql.contains("receipt_digest")
            || sql.contains("revival")
        {
            return ret(FixtureRow::new().text("s", ts_str.clone()));
        }
        if sql.contains("AS head") {
            return ret(FixtureRow::new().json("j", json!({"commit_sha": "a".repeat(40)})));
        }
        ret(FixtureRow::new().json("j", sample_doc.clone()))
    });
}

pub(super) fn sample_work_store(sessions: &ScriptedSessionProvider, owner: &str) -> PgWorkStore {
    PgWorkStore::new(
        Arc::new(sessions.clone()),
        owner.to_string(),
        vec!["homelab".to_string()],
        10,
        crate::work_store::ReviewPolicy::agent_defaults(),
    )
}

#[test]
fn workflow_tx_factory_candidates_and_core_mutations_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    register_workflow_dispatcher(&sessions, uid);

    let factory = PgWorkflowTxFactory::new(
        Arc::new(sessions.clone()),
        "codex".into(),
        vec!["homelab".into()],
    );
    assert_eq!(factory.owner(), "codex");
    assert_eq!(factory.allowed_projects(), &["homelab"]);

    // Scope mismatch check in with_transitions
    let wrong_store = sample_work_store(&sessions, "other");
    assert!(factory.with_transitions(wrong_store).is_err());

    let store = sample_work_store(&sessions, "codex");
    let factory = PgWorkflowTxFactory::new(
        Arc::new(sessions.clone()),
        "codex".into(),
        vec!["homelab".into()],
    )
    .with_transitions(store)
    .unwrap();

    // Candidate scans
    let digests = vec!["b".repeat(64)];
    assert!(!factory
        .native_timeout_candidates(false, &digests)
        .unwrap()
        .is_empty());
    assert!(!factory.peer_verdict_candidates().unwrap().is_empty());
    assert!(!factory.preparation_candidates().unwrap().is_empty());
    assert!(!factory.readiness_candidates().unwrap().is_empty());
    assert!(!factory.quota_candidates().unwrap().is_empty());
    assert!(!factory
        .handoff_candidates(&["codex".into()], Some(("2026-12-05T12:00:00Z", uid)))
        .unwrap()
        .is_empty());
    assert!(!factory.superseding_candidates().unwrap().is_empty());
    assert!(!factory
        .feedback_recovery_candidates(&["err".into()])
        .unwrap()
        .is_empty());

    let actor = Actor::new(ActorKind::Operator, "leonardo");
    let sha = "a".repeat(64);
    let scope = RetryScope::new("codex", "homelab", "native_workflow", uid).unwrap();

    factory
        .run(true, &mut |tx| {
            let _ = tx.scope_id();
            assert_eq!(tx.owner(), "codex");
            tx.project_lock("homelab")?;
            tx.savepoint("sp")?;
            tx.rollback_to_savepoint("sp")?;
            tx.release_savepoint("sp")?;
            tx.notify_jobs()?;
            tx.insert_event(
                "homelab",
                uid,
                "checkpoint",
                json!({}),
                &actor,
                Some("c"),
                Some("d"),
                true,
            )?;
            assert!(tx.workflow(uid, true)?.is_some());
            assert!(tx.task(uid, false)?.is_some());
            assert!(tx.task_in_project("homelab", uid, true)?.is_some());
            assert!(!tx.tasks_of_workflow(uid)?.is_empty());
            tx.lock_workflow_tasks(uid)?;
            assert!(tx.workflow_review(uid, true)?.is_some());
            assert!(tx.action(uid, false)?.is_some());
            assert!(tx.action_by_source(uid, "decide", "k1")?.is_some());
            assert!(!tx
                .actions_by_source_prefix(uid, Some("decide"), "k")?
                .is_empty());
            assert!(!tx.actions_by_source_prefix(uid, None, "k")?.is_empty());
            assert_eq!(
                tx.count_actions_by_source_prefix(uid, Some("decide"), "k")?,
                3
            );
            assert!(tx.attempt(uid, uid)?.is_some());
            assert!(!tx.attempts_of_task(uid)?.is_empty());
            assert!(tx.receipt_by_id(uid, uid)?.is_some());
            assert!(tx.receipt_for_attempt(uid, uid, 1)?.is_some());
            assert!(tx.review_row(uid, true)?.is_some());
            assert!(tx.latest_local_review("homelab", uid, uid)?.is_some());
            assert!(tx.plan_decision(uid)?.is_some());
            assert!(tx.budget("homelab", uid)?.is_some());
            assert!(!tx.readiness(Some(&digests))?.is_empty());
            assert!(!tx.readiness(None)?.is_empty());
            assert!(tx.role_granted(uid, "codex", "implement")?);
            assert!(tx.policy_drifted(uid, &json!({"x": 1}))?.is_some());
            assert!(tx.artifact(uid, uid)?.is_object());
            assert!(tx.owner_continuation_used(uid)?);
            assert!(tx.revival_floor(uid)?.is_some());
            assert!(!tx.retained_sources(uid)?.is_empty());
            assert_eq!(tx.queue_count("homelab")?, 3);
            assert_eq!(tx.max_review_no("homelab", uid)?, Some(2));
            assert_eq!(tx.review_identity(uid)?, Some((uid, uid)));
            tx.lock_task(uid)?;
            assert!(tx.lease_valid(uid)?);
            assert!(tx.action_lease_state(uid)?.is_some());
            assert_eq!(tx.workflow_state(uid)?, Some((true, "implement".into())));
            assert!(tx.revival_live(uid)?);
            assert!(tx.operator_cancelled(uid)?);

            // Mutations
            tx.insert_task(&json!({
                "id": uid.to_string(),
                "owner_id": "codex",
                "revision": 1,
                "created_at": Value::Null,
            }))?;
            assert_eq!(
                tx.queue_workflow_review(&json!({"workflow_review_id": uid.to_string()}))?,
                Some(uid)
            );
            assert_eq!(
                tx.insert_action(&json!({"action_id": uid.to_string()}))?,
                uid
            );
            tx.insert_action_if_absent(&json!({"action_id": uid.to_string()}))?;
            assert_eq!(tx.update_workflow(uid, &json!({"phase": "implement"}))?, 1);
            assert_eq!(tx.update_task(uid, &json!({"status": "running"}))?, 1);
            assert_eq!(
                tx.update_workflow_review(uid, &json!({"status": "decided"}))?,
                1
            );
            assert_eq!(tx.update_action(uid, &json!({"status": "completed"}))?, 1);
            assert_eq!(
                tx.update_review_row(uid, &json!({"status": "approved"}))?,
                1
            );
            assert_eq!(tx.set_workflow_phase(uid, "repair")?, Some(uid));
            assert!(!tx.cancel_workflow_tasks(uid)?.is_empty());
            assert!(!tx.escalate_workflow_tasks(uid)?.is_empty());
            tx.cancel_pending_actions(uid)?;
            tx.handoff_pending_actions(uid)?;
            assert!(tx.claim_action("w1")?.is_some());
            assert!(!tx.recover_workflows()?.is_empty());
            assert!(!tx.recover_tasks(uid, "homelab")?.is_empty());
            assert!(tx.peer_review_state(uid)?.is_some());
            assert!(tx.reconciliation_exists("homelab", uid, uid)?);
            assert!(tx.latest_publication(uid)?.is_some());
            assert!(tx.merge_action_active(uid)?);
            tx.ensure_decide_action(uid, "src-k")?;
            assert!(!tx.hosted_merge_candidates(uid)?.is_empty());
            tx.insert_merge_action(uid, "homelab", uid, &"a".repeat(40))?;
            for check in [
                BusyCheck::PeerSource,
                BusyCheck::Ingress,
                BusyCheck::ModelRoute,
                BusyCheck::Preparation,
                BusyCheck::QuotaWait,
                BusyCheck::NativeCiRecovery,
            ] {
                assert!(tx.workflow_busy(uid, check)?);
            }
            assert!(tx.writer_active(uid)?);

            // RetryEvents
            assert!(tx
                .observe_failure(&scope, "planning", "s", &sha, &[], "p", &[])?
                .is_object());
            assert!(tx.reserve(uid, "act")?.is_object());
            assert!(tx
                .resolve_verified(&scope, "planning", "s", &sha, None)?
                .is_object());
            assert_eq!(tx.resolve_open_scope(&scope)?, 2);
            assert!(tx.adopt_legacy(uid, 1, "s", &sha)?.is_object());
            Ok(Value::Null)
        })
        .unwrap();

    // Error & rollback branches: amend_retry_allowance P0009, transition project denial
    factory
        .run(false, &mut |tx| {
            sessions.on_sql(
                "amend_agent_retry_policy",
                ScriptedReply::Error(ScriptedError::constraint("P0009", "done")),
            );
            assert!(tx
                .amend_retry_allowance("homelab", uid, &json!({"version": "forge-repair-v1"}))
                .is_ok());
            let authority = forge_work::workflow::BoundDelegatedAuthority::new(
                tx,
                &json!({"workflow_id": uid.to_string(), "phase": "plan"}),
                &json!({"action_id": uid.to_string(), "kind": "decide"}),
                &json!({}),
                &json!({}),
            );
            let req = forge_work::decision_requests::PlanDecideRequest {
                project_alias: "forbidden".into(),
                task_id: uid,
                expected_revision: 1,
                plan_attempt_id: uid,
                plan_sha256: sha.clone(),
                decision: forge_work::work_requests::PlanDecision::Resume,
                agent_profile: "codex".into(),
                idempotency_key: "k".into(),
                note: "n".into(),
                recipe_digest: sha.clone(),
                auto_repair: true,
                actor: actor.clone(),
                cause: None,
            };
            let recipe = PinnedRecipe {
                version: 2,
                backend: "codex".into(),
                model: "gpt".into(),
                resource_profile: "forge-native".into(),
                mode: "implement".into(),
                policy_digest: Some(sha.clone()),
                digest: sha.clone(),
            };
            assert!(tx
                .transition(WorkflowTransition::Plan {
                    request: &req,
                    authority: &authority,
                    recipe: &recipe,
                })
                .is_err());
            Ok(Value::Null)
        })
        .unwrap();

    let _ = test_pg_config("codex");
}
