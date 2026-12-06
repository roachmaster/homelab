//! Offline ScriptedSessionProvider tests covering external_adapter::{tx, retry_events, attempt_evidence, sql, scope}.

use super::PgExternalTxFactory;
use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use forge_work::external_tx::{ExternalTxFactory, LockMode};
use forge_work::retry_events::RetryScope;
use forge_work::work_actors::{Actor, ActorKind};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_postgres::types::Type;
use uuid::Uuid;

fn register_external_dispatcher(sessions: &ScriptedSessionProvider, uid: Uuid) {
    let sample_doc = json!({
        "workflow_id": uid.to_string(),
        "action_id": uid.to_string(),
        "task_id": uid.to_string(),
        "id": uid.to_string(),
        "root_task_id": uid.to_string(),
        "project_alias": "homelab",
        "revision": 2,
        "status": "queued",
        "kind": "verify",
        "intent": {},
        "result": {},
        "cancelled": true,
        "attempt_id": uid.to_string(),
    });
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
        if sql.starts_with("SELECT to_jsonb") || sql.starts_with("WITH ins AS") {
            return ret(FixtureRow::new().json("j", sample_doc.clone()));
        }
        if sql.contains("AS enabled")
            || sql.contains("AS belongs")
            || sql.contains("AS active")
            || sql.contains("AS cancelled")
            || sql.contains("AS available")
            || sql.contains("to_regprocedure")
        {
            return ret(FixtureRow::new().bool("b", true));
        }
        if sql.contains("retry_event_resolve_open_scope") {
            return ret(FixtureRow::new().i32("resolved", 2));
        }
        if sql.contains("RETURNING revision") || sql.contains("AS now_ns") {
            return ret(FixtureRow::new().i64("n", 3));
        }
        if sql.contains("SELECT w.author_profile") || sql.contains("SELECT unit_name") {
            return ret(FixtureRow::new().text("s", "codex"));
        }
        if sql.contains("SELECT content FROM forge_agent.coding_result_chunks") {
            return ret(FixtureRow::new().text("content", "chunk-0"));
        }
        if sql.contains("AS assignment_id") || sql.contains("SELECT reviewer_task_id") {
            return ret(FixtureRow::new().uuid("u", uid));
        }
        ret(FixtureRow::new().json("j", sample_doc.clone()))
    });
}

#[test]
fn external_tx_exercises_all_methods_and_sql_bindings_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    register_external_dispatcher(&sessions, uid);

    let factory = PgExternalTxFactory::new(Arc::new(sessions.clone()), "codex".into());
    assert_eq!(factory.owner(), "codex");

    let actor = Actor::new(ActorKind::Operator, "leonardo");
    let sha = "a".repeat(64);
    let scope = RetryScope::new("codex", "homelab", "external_workflow", uid).unwrap();

    factory
        .run(true, &mut |tx| {
            assert_eq!(tx.owner(), "codex");
            tx.savepoint("sp1")?;
            tx.rollback_to_savepoint("sp1")?;
            tx.release_savepoint("sp1")?;
            tx.notify_jobs()?;
            tx.notify_delivery()?;
            tx.insert_event(
                "homelab",
                uid,
                "checkpoint",
                json!({"ok": true}),
                &actor,
                Some("manual"),
                Some("detail"),
                true,
            )?;
            assert!(tx.lock_task_row("homelab", uid)?);
            assert!(tx.scope_enabled("homelab", "ext", true)?);
            assert_eq!(tx.enqueue("homelab", uid)?, uid);
            assert!(tx.catalogue()?.is_object());
            tx.reconcile_external()?;
            assert!(tx.artifact_by_task("homelab", uid)?.is_some());
            assert_eq!(tx.enqueue_v2("homelab", uid)?, uid);
            tx.insert_context(uid, "ctx", &sha)?;
            assert!(tx.workflow_for_task("homelab", uid)?.is_some());
            assert_eq!(
                tx.workflow_author_for_task("homelab", uid)?.as_deref(),
                Some("codex")
            );
            assert!(tx
                .workflow_by_identity("homelab", uid, uid, false)?
                .is_some());
            assert!(tx
                .workflow_by_identity("homelab", uid, uid, true)?
                .is_some());
            assert!(tx.workflow_by_join("homelab", uid)?.is_some());

            let wf_row = json!({
                "workflow_id": uid.to_string(),
                "owner_id": "codex",
                "project_alias": "homelab",
                "root_task_id": uid.to_string(),
                "active_task_id": uid.to_string(),
                "phase": "plan",
                "plan_revisions": 1,
                "code_revisions": 0,
                "enabled": true,
                "state": {"step": 1},
                "revision": 1,
                "created_at": Value::Null,
            });
            let (_, created) = tx.create_workflow(&wf_row)?;
            assert!(created);
            assert_eq!(tx.save_workflow(&wf_row)?, Some(3));
            assert_eq!(tx.update_workflow_state(uid, &json!({"x": 1}), Some(1))?, 1);
            assert_eq!(tx.update_workflow_state(uid, &json!({"x": 2}), None)?, 1);

            tx.insert_workflow_task("homelab", uid, uid, "author")?;
            assert!(tx.related_task("homelab", uid, uid)?);
            assert!(!tx.leased_workflows(&["homelab".into()])?.is_empty());
            assert!(!tx.discover_tasks("homelab", "muse")?.is_empty());
            assert!(tx.task_row("homelab", uid, true)?.is_some());
            assert_eq!(
                tx.update_task_row("homelab", uid, &json!({"status": "running"}))?,
                1
            );
            tx.insert_task_row(&json!({"id": uid.to_string(), "owner_id": "codex"}))?;
            assert!(!tx.workflow_tasks_locked(uid)?.is_empty());
            assert_eq!(tx.clock_now()?, 3);
            assert!(tx.task_attempt_active(uid)?);
            assert!(tx.attempts_active(uid)?);
            assert!(tx.actions_active(uid)?);
            assert!(tx.tasks_active(uid)?);
            assert!(tx.any_active(uid)?);
            assert!(tx.cancel_receipt_exists(&[uid])?);
            assert!(tx.cancel_receipt_exists(&[uid, Uuid::new_v4()])?);
            assert!(tx.control_receipt("homelab", uid, "k1")?.is_some());
            tx.insert_control_receipt("homelab", uid, "cancel", "k1", &sha, 1, 2, &json!({}))?;

            tx.insert_review_row(&json!({"review_id": uid.to_string(), "target_json": "{}"}))?;
            for mode in [LockMode::None, LockMode::Update, LockMode::Share] {
                assert!(tx.review_row(uid, mode)?.is_some());
            }
            assert_eq!(
                tx.update_review_row(uid, &json!({"status": "approved"}))?,
                1
            );
            assert_eq!(tx.reviewing_reviewer_task(uid)?, Some(uid));
            assert!(tx.action_by_key(uid, "verify", "k1")?.is_some());
            assert!(tx.expire_action(uid)?.is_some());
            assert!(tx
                .insert_action_row(&json!({"action_id": uid.to_string()}))
                .is_ok());
            assert!(tx.action_row(uid, uid, true)?.is_some());
            assert!(tx.action_row(uid, uid, false)?.is_some());
            assert!(!tx.verify_actions(uid)?.is_empty());
            assert_eq!(tx.fail_open_actions(uid, &json!({"failed": true}))?, 1);

            assert!(tx.native_attempt("homelab", uid, uid, 1)?.is_some());
            assert_eq!(tx.result_chunks("homelab", uid, uid)?, vec!["chunk-0"]);
            assert!(tx
                .failed_attempt("homelab", uid, uid, 1, "failed", "s")?
                .is_some());
            assert!(tx
                .failed_attempt("homelab", uid, uid, 1, "needs_reconcile", "s")?
                .is_some());
            assert!(tx.reconciliation_by("homelab", uid, uid, uid)?.is_some());
            assert_eq!(tx.attempt_unit_name(uid)?.as_deref(), Some("codex"));
            assert!(tx.existing_override(uid)?.is_some());
            tx.insert_plan_override(&json!({
                "workflow_id": uid.to_string(),
                "created_at": "2026-12-05T12:00:00Z",
            }))?;

            // RetryEvents impl on ExternalTxImpl
            assert!(tx
                .observe_failure(
                    &scope,
                    "planning",
                    "src-1",
                    &sha,
                    &["infrastructure".into()],
                    "p1",
                    &["p0".into()],
                )?
                .is_object());
            assert!(tx.reserve(uid, "act-1")?.is_object());
            assert!(tx
                .resolve_verified(&scope, "planning", "src-1", &sha, Some("p1"))?
                .is_object());
            assert_eq!(tx.resolve_open_scope(&scope)?, 2);
            assert!(tx.adopt_legacy(uid, 1, "src-1", &sha)?.is_object());
            Ok(Value::Null)
        })
        .unwrap();

    // Validation failures + conflict branches + empty update_row error
    factory
        .run(false, &mut |tx| {
            // create_workflow conflict fallback path
            sessions.on_sql("WITH ins AS", ScriptedReply::OptionalRow(None));
            let wf_row = json!({
                "workflow_id": uid.to_string(),
                "owner_id": "codex",
                "project_alias": "homelab",
                "root_task_id": uid.to_string(),
            });
            let (_, created) = tx.create_workflow(&wf_row)?;
            assert!(!created);

            assert_eq!(tx.update_task_row("homelab", uid, &json!({}))?, 1);
            assert!(tx.reserve(uid, "").is_err());
            assert!(tx.adopt_legacy(uid, -1, "src", &sha).is_err());
            assert!(tx
                .observe_failure(
                    &scope,
                    "planning",
                    "s",
                    &sha,
                    &["planning".into()],
                    "p",
                    &[]
                )
                .is_err());
            Ok(Value::Null)
        })
        .unwrap();

    sessions.assert_executed_sql("forge_external_workflow.plan_approve_overrides");
    let _ = Type::TEXT;
}
