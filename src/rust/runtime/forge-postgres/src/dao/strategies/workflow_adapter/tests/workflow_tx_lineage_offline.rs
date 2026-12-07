//! Offline ScriptedSessionProvider tests covering workflow_adapter retry_receipts,
//! plan_lineage, feedback_followup, and transition execution paths.

use super::PgWorkflowTxFactory;
use crate::boot::memory::ScriptedSessionProvider;
use forge_work::workflow_tx::WorkflowTxFactory;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

use super::offline_core_tests as helpers;

#[test]
fn workflow_tx_retry_receipts_plan_lineage_and_feedback_followup_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    helpers::register_workflow_dispatcher(&sessions, uid);

    let store = helpers::sample_work_store(&sessions, "codex");
    let factory = PgWorkflowTxFactory::new(
        Arc::new(sessions.clone()),
        "codex".into(),
        vec!["homelab".into()],
    )
    .with_transitions(store)
    .unwrap();
    let sha = "a".repeat(64);

    factory
        .run(false, &mut |tx| {
            // tx_retry_receipts
            assert!(tx.amend_policy_available()?);
            assert!(!tx
                .allowance_workflows(Some(("2026-12-05T12:00:00Z", uid)))?
                .is_empty());
            assert!(!tx
                .allowance_manual_tasks(&json!({"version": "forge-repair-v1"}), None)?
                .is_empty());
            tx.amend_retry_allowance("homelab", uid, &json!({"version": "forge-repair-v1"}))?;
            assert!(tx.control_receipt("homelab", uid, "k1")?.is_some());
            assert!(tx.deadline_witnessed(uid, uid, "2026-12-05T12:00:00Z")?);
            assert!(tx.blocked_event(uid, "2026-12-05T12:00:00Z")?);
            assert!(tx.sibling_failure(uid, uid)?);
            assert!(!tx
                .legacy_deadline_actions(uid, "homelab", uid, "2026-12-05T12:00:00Z")?
                .is_empty());
            assert!(tx.retained_resume_receipt(uid, uid, "k1")?.is_some());
            assert!(tx
                .action_by_source_review(uid, uid, "decide", "sk", true)?
                .is_some());
            assert_eq!(
                tx.insert_workflow_review(&json!({"workflow_review_id": uid.to_string()}))?,
                uid
            );
            assert_eq!(tx.insert_readiness_successor(uid, uid, "ok")?, uid);

            // F4e provider model-route probes
            assert!(!tx.model_route_actions("homelab", uid)?.is_empty());
            assert!(tx.newer_plan_task_exists(
                "homelab",
                uid,
                uid,
                "2026-12-05T12:00:00Z",
                true
            )?);
            assert!(tx.newer_plan_task_exists(
                "homelab",
                uid,
                uid,
                "2026-12-05T12:00:00Z",
                false
            )?);
            assert!(tx.workflow_task_blocked("homelab", uid)?);
            assert!(tx.operator_cancel_event_exists(uid)?);
            assert_eq!(
                tx.successful_route_attempt("homelab", uid, "codex", "gpt")?,
                Some(uid)
            );
            assert_eq!(tx.quota_resume_used(uid, "ep1")?, 3);
            assert!(tx.workflow_review_open(uid)?);
            assert!(tx.plan_resume_exists("homelab", uid, uid)?);
            assert!(!tx
                .readiness_for_worker("w1", uid, &sha, "2026-12-05T12:00:00Z")?
                .is_empty());
            assert!(tx.binary_pin_busy("homelab", uid, uid, "2026-12-05T12:00:00Z")?);

            // F4f continuation & tx_plan_lineage
            assert_eq!(tx.workflow_root("homelab", uid)?, Some(uid));
            assert_eq!(tx.task_workflow("homelab", uid)?, Some(uid));
            assert!(tx.continuation_source("homelab", uid, uid)?.is_object());
            assert!(tx.delivery_head("homelab")?.is_some());
            assert_eq!(
                tx.continuation_receipt_action(uid, uid, Some("decide"))?,
                Some(uid)
            );
            assert_eq!(tx.continuation_receipt_action(uid, uid, None)?, Some(uid));
            assert!(tx.startup_action_intent(uid, uid)?.is_some());
            assert!(!tx.reviews_of_attempt(uid, uid)?.is_empty());
            assert_eq!(tx.result_chunk_count(uid)?, 3);
            assert!(!tx.workflow_review_decided_plan(uid, uid, uid)?.is_empty());
            assert!(tx.plan_receipt_digest(uid, uid, 1)?.is_some());
            assert!(!tx.materialization_markers(uid, uid)?.is_empty());
            assert!(tx.plan_direction_busy(uid)?);
            assert!(tx.plan_source_present()?);
            assert!(tx.plan_lineage_busy(uid, uid, uid)?);
            assert!(tx.cancel_receipt_exists("homelab", &[uid])?);
            assert!(!tx.verified_local_reviews("homelab", uid)?.is_empty());
            assert!(tx.postfix_event_state("homelab", uid, uid)?.is_some());
            assert!(tx.unstarted_busy(uid, uid, uid)?);
            assert!(tx.continuation_busy(uid)?);
            assert_eq!(
                tx.insert_action_returning(&json!({"action_id": uid.to_string()}))?,
                Some(uid)
            );
            assert!(!tx.handoff_actions("homelab", uid)?.is_empty());
            assert!(tx
                .quota_source_attempt("homelab", "codex", "gpt")?
                .is_some());
            assert!(tx.handoff_busy(uid, uid)?);
            assert!(tx.latest_receipt("homelab", uid, uid)?.is_some());
            assert!(tx
                .correction_receipt("homelab", uid, uid, 1, Some(uid))?
                .is_some());
            assert!(tx
                .correction_receipt("homelab", uid, uid, 1, None)?
                .is_some());
            assert!(tx.any_live_attempt(uid)?);
            assert!(tx.correction_busy(uid, Some(uid))?);
            assert!(tx.correction_busy(uid, None)?);
            assert!(!tx.correction_replay_actions(uid, uid, "k1")?.is_empty());
            assert!(tx.superseding_available()?);
            assert!(tx.superseding_busy(uid)?);
            assert!(tx.deciding_action(uid, uid, "sk")?.is_some());

            // tx_feedback_followup via dispatch_feedback macro
            assert!(tx.other_actions_busy(uid, uid)?);
            assert!(tx.feedback_packet(uid, "homelab", uid)?.is_some());
            assert!(tx.feedback_review("homelab", uid, uid)?.is_some());
            assert!(tx.recovery_busy(uid, uid)?);
            assert!(tx.recovery_budget(uid)?.is_object());
            assert!(tx.recovery_attempt_ready("2026-12-05T12:00:00Z")?);
            assert_eq!(tx.feedback_resume_used(uid, "fb-1")?, 1);
            assert_eq!(
                tx.needs_reconcile_witness(
                    "homelab",
                    uid,
                    &uid.to_string(),
                    "2026-12-05T12:00:00Z"
                )?,
                Some(uid)
            );
            assert_eq!(tx.previous_attempt_id("homelab", uid, 2)?, Some(uid));
            assert!(tx.author_feedback_proof(uid, "repair")?.is_some());
            assert!(!tx
                .owner_source_history(uid, "sk", "sk%", &["p1".into()], 10)?
                .is_empty());
            assert!(!tx
                .owner_followup_actions("homelab", uid, "sk%", "p1", &uid.to_string(), "k1")?
                .is_empty());
            assert!(tx.owner_followup_orphaned(uid, "sk%", "p1")?);
            assert!(tx.owner_workflow_busy(uid)?);
            assert_eq!(tx.deadline_retry_count(uid)?, 2);
            assert_eq!(tx.verification_retries_sum(uid, uid)?, 2);
            assert!(!tx
                .receipt_review_actions("homelab", uid, &uid.to_string(), &["p1".into()])?
                .is_empty());
            assert!(tx.latest_review("homelab", uid)?.is_some());
            assert!(tx.peer_for_source_review(uid, uid, uid)?.is_some());
            assert!(tx.decided_action_for_review(uid, uid)?.is_some());
            assert!(tx.critic_attempt_binding("homelab", uid, uid)?.is_some());
            assert!(tx.owner_capability()?.is_some());
            tx.insert_control_receipt("homelab", uid, "cancel", "k1", &sha, 1, 2, &json!({}))?;
            assert_eq!(
                tx.owner_queue_task("homelab", uid, &sha, uid, &sha, "note")?,
                Some(3)
            );
            assert_eq!(
                tx.make_feedback(uid, uid, "summary", &json!([]))?,
                Some(uid)
            );
            assert!(tx.feedback_by_id(uid)?.is_some());
            assert_eq!(tx.clear_pending_review(uid, uid)?, 1);
            Ok(Value::Null)
        })
        .unwrap_or_else(|err| {
            panic!(
                "failed ({err:?}), last sql: {:?}",
                sessions.sql_log().last()
            )
        });

    sessions.assert_executed_sql("coding_make_feedback");
}
