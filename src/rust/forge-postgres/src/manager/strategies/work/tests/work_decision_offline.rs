//! Offline ScriptedSessionProvider tests for WorkDecisionPort,
//! work_decision_{plan,review}, work_decision_more/{handoff,repair,review_retry},
//! work_control, work_control_policy, and WorkflowTransition::transition paths.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::dao::strategies::workflow_adapter::PgWorkflowTxFactory;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::Utc;
use forge_work::agent_handoff::BoundAuthorHandoffAuthority;
use forge_work::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest, ReviewDecision,
};
use forge_work::model_route::{BoundBinaryPinAuthority, BoundProviderModelAuthority};
use forge_work::operator_dtos::AuthorHandoff;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::plan_lineage::BoundPlanLineageAuthority;
use forge_work::reviewer_correction::BoundReviewerCorrectionAuthority;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_requests::{PlanDecision, ResumeRequest};
use forge_work::workflow::BoundDelegatedAuthority;
use forge_work::workflow_continuation::{BoundPlanDirectionAuthority, BoundUnstartedPlanAuthority};
use forge_work::workflow_ingress::{BoundNativeRetryAuthority, BoundPreparationRetryAuthority};
use forge_work::workflow_transition::WorkflowTransition;
use forge_work::workflow_tx::WorkflowTxFactory;
use forge_work::WorkDecisionPort;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn sha64(c: char) -> String {
    std::iter::repeat(c).take(64).collect()
}

fn sha40(c: char) -> String {
    std::iter::repeat(c).take(40).collect()
}

fn make_store(sessions: &ScriptedSessionProvider) -> PgWorkStore {
    PgWorkStore::new(
        Arc::new(sessions.clone()),
        "codex",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
}

fn task_summary_row(uid: Uuid, mode: &str, status: &str, rev: i64) -> FixtureRow {
    FixtureRow::new()
        .uuid("id", uid)
        .uuid("correlation_id", uid)
        .text("project_alias", "homelab")
        .text("base_revision", sha40('a'))
        .text("mode", mode)
        .text("agent_profile", "codex")
        .text("recipe_digest", sha64('c'))
        .text("status", status)
        .i64("revision", rev)
        .timestamp("created_at", Utc::now())
        .opt_text("title", Some("Test task"))
        .bool("workflow_required", false)
        .opt_text("workflow_phase", None)
}

fn control_task_row(
    uid: Uuid,
    attempt_id: Uuid,
    mode: &str,
    status: &str,
    rev: i64,
    workflow_id: Option<Uuid>,
) -> FixtureRow {
    let recipe = json!({"version": 2, "backend": "codex", "model": "gpt", "mode": mode});
    FixtureRow::new()
        .uuid("id", uid)
        .uuid("correlation_id", uid)
        .text("owner_id", "codex")
        .text("project_alias", "homelab")
        .text("status", status)
        .text("mode", mode)
        .opt_uuid("plan_decision_id", Some(uid))
        .i64("revision", rev)
        .opt_uuid("latest_attempt_id", Some(attempt_id))
        .bool("review_required", true)
        .bool("workflow_required", false)
        .text("base_revision", sha40('a'))
        .opt_uuid("workflow_id", workflow_id)
        .opt_uuid("repair_root_task_id", None)
        .opt_uuid("workflow_review_id", None)
        .opt_text("title", Some("Test task"))
        .json("pinned_recipe", recipe)
        .text("recipe_digest", sha64('c'))
        .text("agent_profile", "codex")
        .opt_timestamp("cancelled_at", None)
        .opt_text("resume_workspace_digest", Some("ws-digest-1"))
}

fn review_row(uid: Uuid, attempt_id: Uuid, rev: i64, findings: Value) -> FixtureRow {
    FixtureRow::new()
        .uuid("review_id", uid)
        .opt_uuid("attempt_id", Some(attempt_id))
        .text("status", "changes_requested")
        .json(
            "verification",
            json!({
                "checks_passed": true,
                "cleanup_confirmed": true,
                "candidate_workspace_digest": "ws-digest-1"
            }),
        )
        .opt_text("candidate_commit", Some(&sha40('d')))
        .opt_text("gate_manifest_sha256", Some(&sha64('e')))
        .json("findings", findings)
        .json("verified_finding_ids", json!([]))
        .i32("infrastructure_retries", 0)
        .i64("source_revision", rev)
}

fn install_base_decision_handlers(
    sessions: &ScriptedSessionProvider,
    uid: Uuid,
    attempt_id: Uuid,
    state: Arc<Mutex<(String, String, i64)>>,
) {
    let impl_recipe = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt",
        "mode": "implement",
        "generation_token_limit": Value::Null
    });
    let plan_recipe = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt",
        "mode": "plan",
        "generation_token_limit": Value::Null
    });

    sessions.on_sql("INSERT INTO ", ScriptedReply::Affected(1));
    sessions.on_sql("UPDATE ", ScriptedReply::Affected(1));
    sessions.on_sql(
        "SELECT coalesce((SELECT (b.policy",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_i32("max_infrastructure_retries", Some(3))
        ]),
    );
    sessions.on_sql(
        "SELECT 1 FROM forge_agent.coding_publications",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "status IN ('published','failed')",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("one", 1)]),
    );
    sessions.on_sql("coding_hosted_checks", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT event_id FROM forge_agent.coding_events",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("event_id", uid)]),
    );
    sessions.on_sql(
        "SELECT count(*) AS pending FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("pending", 0)]),
    );
    sessions.on_sql(
        "SELECT workspace_digest FROM forge_agent.coding_reconciliation_receipts",
        ScriptedReply::Rows(vec![
            FixtureRow::new().text("workspace_digest", "ws-digest-1")
        ]),
    );
    sessions.on_sql(
        "SELECT pinned_recipe FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![
            FixtureRow::new().json("pinned_recipe", impl_recipe.clone())
        ]),
    );
    sessions.on_sql(
        "SELECT pinned_recipe FROM forge_agent.coding_attempts",
        ScriptedReply::Rows(vec![
            FixtureRow::new().json("pinned_recipe", impl_recipe.clone())
        ]),
    );
    sessions.on_sql(
        "SELECT agent_profile, pinned_recipe, recipe_digest FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("agent_profile", "codex")
            .json("pinned_recipe", impl_recipe.clone())
            .text("recipe_digest", sha64('c'))]),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.coding_feedback",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("feedback_id", uid)]),
    );
    sessions.on_sql(
        "SELECT forge_agent.coding_make_feedback",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_text("feedback_id", Some(&uid.to_string()))
        ]),
    );
    sessions.on_sql(
        "SELECT forge_agent.coding_schedule_repair",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_text("repair_task_id", Some(&uid.to_string()))
        ]),
    );
    sessions.on_sql(
        "SELECT forge_agent.coding_queue_approved_review",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_text("queued", Some(&uid.to_string()))
        ]),
    );
    sessions.on_sql(
        "RETURNING review_id",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("review_id", Uuid::new_v4())]),
    );
    sessions.on_sql(
        "RETURNING revision",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("revision", 2)]),
    );
    sessions.on_sql(
        "SELECT t.id, t.correlation_id",
        ScriptedReply::Rows(vec![task_summary_row(
            uid,
            "implement",
            "awaiting_review",
            2,
        )]),
    );

    let st_tasks = state.clone();
    let st_tasks2 = state.clone();
    sessions.on_sql_fn(
        "SELECT * FROM forge_agent.coding_tasks WHERE (owner_id, project_alias, id) = ($1, $2, $3) FOR UPDATE",
        move |_| {
            let (mode, status, rev) = st_tasks2.lock().unwrap().clone();
            Ok(crate::io_client::StatementResult::Rows(vec![
                control_task_row(uid, attempt_id, &mode, &status, rev, Some(uid)).build(),
            ]))
        },
    );
    sessions.on_sql_fn(
        "SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",
        move |_| {
            let (mode, status, rev) = st_tasks.lock().unwrap().clone();
            Ok(crate::io_client::StatementResult::Rows(vec![
                control_task_row(uid, attempt_id, &mode, &status, rev, Some(uid)).build(),
            ]))
        },
    );
    sessions.on_sql_fn(
        "SELECT * FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4",
        move |_| {
            Ok(crate::io_client::StatementResult::Rows(vec![
                FixtureRow::new()
                    .text("phase", "stopped")
                    .bool("reservation_active", false)
                    .opt_timestamp("lease_expires_at", None)
                    .opt_timestamp("published_at", Some(Utc::now()))
                    .opt_text("result_sha256", Some(&sha64('b')))
                    .json("pinned_recipe", plan_recipe.clone())
                    .build(),
            ]))
        },
    );
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND review_id=$4 FOR UPDATE",
        ScriptedReply::Rows(vec![review_row(uid, attempt_id, 1, json!([]))]),
    );
    let _ = state;
}

#[test]
fn plan_decide_paths_and_rejections_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let state = Arc::new(Mutex::new((
        "plan".to_string(),
        "awaiting_review".to_string(),
        1i64,
    )));
    install_base_decision_handlers(&sessions, uid, attempt_id, state.clone());
    let store = make_store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");

    let mut req = PlanDecideRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        plan_attempt_id: attempt_id,
        plan_sha256: sha64('b'),
        decision: PlanDecision::Resume,
        agent_profile: "codex".into(),
        idempotency_key: "k-plan-1".into(),
        note: "looks good".into(),
        recipe_digest: sha64('c'),
        auto_repair: true,
        actor: actor.clone(),
        cause: None,
    };
    let out = store.plan_decide(&req).unwrap();
    assert!(!out.replayed);

    req.decision = PlanDecision::Revise;
    req.idempotency_key = "k-plan-2".into();
    req.note = "tighten scope".into();
    assert!(!store.plan_decide(&req).unwrap().replayed);

    req.decision = PlanDecision::Cancel;
    req.idempotency_key = "k-plan-3".into();
    assert!(!store.plan_decide(&req).unwrap().replayed);

    // Invalid request checks (uppercase sha, empty revise note, forbidden project)
    let mut bad = req.clone();
    bad.plan_sha256 = "Z".repeat(64);
    assert!(store.plan_decide(&bad).is_err());
    bad.plan_sha256 = sha64('b');
    bad.decision = PlanDecision::Revise;
    bad.note = "   ".into();
    assert!(store.plan_decide(&bad).is_err());

    // Replay & idempotency conflict
    let intent = forge_work::control_replay::plan(&req).intent_digest;
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "plan_decide")
            .text("intent_digest", &intent)
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(store.plan_decide(&req).unwrap().replayed);
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "plan_decide")
            .text("intent_digest", sha64('f'))
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(store.plan_decide(&req).is_err());

    // State/revision/attempt mismatches
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![]),
    );
    *state.lock().unwrap() = ("plan".into(), "awaiting_review".into(), 9);
    assert!(store.plan_decide(&req).is_err());
    *state.lock().unwrap() = ("implement".into(), "awaiting_review".into(), 1);
    assert!(store.plan_decide(&req).is_err());
    *state.lock().unwrap() = ("plan".into(), "awaiting_review".into(), 1);
    let mut bad_attempt = req.clone();
    bad_attempt.plan_attempt_id = Uuid::new_v4();
    assert!(store.plan_decide(&bad_attempt).is_err());
}

#[test]
fn review_decide_all_verdicts_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let state = Arc::new(Mutex::new((
        "implement".to_string(),
        "awaiting_review".to_string(),
        1i64,
    )));
    install_base_decision_handlers(&sessions, uid, attempt_id, state.clone());
    let store = make_store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");

    let mut req = ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        review_id: uid,
        decision: ReviewDecision::Approve,
        agent_profile: Some("codex".into()),
        note: "approved".into(),
        idempotency_key: "rev-approve".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: Some(sha64('c')),
        actor: actor.clone(),
    };
    assert!(!store.review_decide(&req).unwrap().replayed);

    // Repair verdict merges open findings & calls make_feedback / schedule_repair
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND review_id=$4 FOR UPDATE",
        ScriptedReply::Rows(vec![review_row(
            uid,
            attempt_id,
            1,
            json!([{"finding_id": "f1", "status": "open", "summary": "fix"}]),
        )]),
    );
    // Approve must reject unverified open finding
    assert!(store.review_decide(&req).is_err());
    req.verified_finding_ids = vec!["f1".into()];
    assert!(!store.review_decide(&req).unwrap().replayed);
    req.verified_finding_ids.clear();

    req.decision = ReviewDecision::Repair;
    req.idempotency_key = "rev-repair".into();
    req.findings = json!([{"finding_id": "f2", "status": "open", "summary": "new"}]);
    assert!(!store.review_decide(&req).unwrap().replayed);

    // Repair when child differs from parent
    sessions.on_sql(
        "SELECT forge_agent.coding_schedule_repair",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_text("repair_task_id", Some(&Uuid::new_v4().to_string()))
        ]),
    );
    assert!(!store.review_decide(&req).unwrap().replayed);

    // RetryInfrastructure (success, then policy cap exhausted)
    req.decision = ReviewDecision::RetryInfrastructure;
    req.idempotency_key = "rev-retry".into();
    assert!(!store.review_decide(&req).unwrap().replayed);
    sessions.on_sql(
        "SELECT coalesce((SELECT (b.policy",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_i32("max_infrastructure_retries", Some(0))
        ]),
    );
    assert!(store.review_decide(&req).is_err());

    // Escalate
    req.decision = ReviewDecision::Escalate;
    req.idempotency_key = "rev-escalate".into();
    assert!(!store.review_decide(&req).unwrap().replayed);

    // Cancel & not_cancellable on completed task
    req.decision = ReviewDecision::Cancel;
    req.idempotency_key = "rev-cancel".into();
    assert!(!store.review_decide(&req).unwrap().replayed);
    *state.lock().unwrap() = ("implement".into(), "completed".into(), 1);
    assert!(store.review_decide(&req).is_err());

    // External unavailable gates
    assert!(store
        .approve_external_plan_override(&ExternalOverrideRequest {
            project_alias: "homelab".into(),
            workflow_id: uid,
            task_id: uid,
            expected_revision: 1,
            idempotency_key: "ext".into(),
            note: "n".into(),
            actor: actor.clone(),
        })
        .is_err());
    assert!(store
        .recover_external_review_infrastructure(&ExternalRecoveryRequest {
            project_alias: "homelab".into(),
            workflow_id: uid,
            idempotency_key: "ext2".into(),
            note: "n".into(),
            actor,
        })
        .is_err());
}

#[test]
fn repair_publication_retry_and_handoff_author_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let state = Arc::new(Mutex::new((
        "implement".to_string(),
        "completed".to_string(),
        1i64,
    )));
    install_base_decision_handlers(&sessions, uid, attempt_id, state.clone());
    let store = make_store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");

    // 1. Candidate-review repair path
    sessions.on_sql(
        "candidate_commit=$4 ORDER BY review_no DESC LIMIT 1 FOR UPDATE",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("review_id", uid)
            .json(
                "verification",
                json!({"candidate_workspace_digest": "ws-digest-1"}),
            )
            .json("findings", json!([{"finding_id": "f1", "status": "open"}]))]),
    );
    let mut rep = RepairRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        candidate_commit: sha40('d'),
        agent_profile: "codex".into(),
        note: "repair this".into(),
        findings: json!([]),
        idempotency_key: "rep-1".into(),
        recipe_digest: Some(sha64('c')),
        actor: actor.clone(),
    };
    assert!(!store.repair(&rep).unwrap().replayed);

    // 2. Source-review repair path (no candidate review with workspace digest)
    sessions.on_sql(
        "candidate_commit=$4 ORDER BY review_no DESC LIMIT 1 FOR UPDATE",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "phase='source' AND status IN ('pending','checking')",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "AND source_revision IS NOT NULL",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 ORDER BY created_at DESC LIMIT 1",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("receipt_id", uid)
            .text("workspace_digest", "ws-digest-1")]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 ORDER BY created_at DESC LIMIT 1",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("publication_id", uid)
            .opt_uuid("parent_publication_id", None)]),
    );
    sessions.on_sql(
        "SELECT coalesce(max(round),0)+1",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("next_round", 1)]),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.coding_reviews",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("review_id", uid)]),
    );
    rep.idempotency_key = "rep-2".into();
    assert!(!store.repair(&rep).unwrap().replayed);

    // 3. Publication retry (success + replay + rejected status)
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND publication_id=$4 FOR UPDATE",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("publication_id", uid)
            .text("status", "failed")
            .text("commit_sha", sha40('d'))
            .opt_uuid("review_id", Some(uid))]),
    );
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reviews WHERE review_id=$1",
        ScriptedReply::Rows(vec![review_row(uid, attempt_id, 1, json!([]))]),
    );
    let pub_req = PublicationRetryRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        publication_id: uid,
        candidate_commit: sha40('d'),
        note: "retry pub".into(),
        idempotency_key: "pub-1".into(),
        actor: actor.clone(),
    };
    assert!(!store.publication_retry(&pub_req).unwrap().replayed);
    let pub_intent = crate::work_common::intent_digest(&json!({
        "action": "publication_retry",
        "project_alias": pub_req.project_alias,
        "task_id": pub_req.task_id.to_string(),
        "expected_revision": pub_req.expected_revision,
        "publication_id": pub_req.publication_id.to_string(),
        "candidate_commit": pub_req.candidate_commit,
        "note": pub_req.note,
    }));
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "publication_retry")
            .text("intent_digest", &pub_intent)
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(store.publication_retry(&pub_req).unwrap().replayed);

    // 4. HandoffAuthor (normal & quota_blocked)
    *state.lock().unwrap() = ("implement".into(), "quota_blocked".into(), 1);
    let auth = HandoffAuthority::new("ws-digest-1");
    let handoff = HandoffRequest {
        command: json!({
            "project_alias": "homelab",
            "task_id": uid.to_string(),
            "expected_revision": 1
        }),
        target_profile: "codex".into(),
        recipe_digest: sha64('c'),
        workspace_digest: "ws-digest-1".into(),
    };
    assert!(!store.handoff_author(&handoff, &auth).unwrap().replayed);
    *state.lock().unwrap() = ("implement".into(), "queued".into(), 1);
    assert!(!store.handoff_author(&handoff, &auth).unwrap().replayed);
    assert!(store
        .handoff_author(&handoff, &HandoffAuthority::new("other"))
        .is_err());
}

#[test]
fn workflow_transition_arms_and_bound_retry_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let sha = sha64('b');
    let commit = sha40('d');
    let state = Arc::new(Mutex::new((
        "implement".to_string(),
        "awaiting_review".to_string(),
        2i64,
    )));
    install_base_decision_handlers(&sessions, uid, attempt_id, state.clone());

    let task_doc = json!({
        "id": uid.to_string(),
        "owner_id": "codex",
        "project_alias": "homelab",
        "workflow_id": uid.to_string(),
        "latest_attempt_id": attempt_id.to_string(),
        "revision": 2,
        "mode": "implement",
        "status": "awaiting_review",
        "workflow_required": true,
        "cancelled_at": Value::Null,
        "workflow_review_id": Value::Null,
        "resume_workspace_digest": "ws-digest-1",
    });
    let plan_task_doc = json!({
        "id": uid.to_string(),
        "owner_id": "codex",
        "project_alias": "homelab",
        "workflow_id": uid.to_string(),
        "latest_attempt_id": attempt_id.to_string(),
        "revision": 2,
        "mode": "plan",
        "status": "awaiting_review",
        "workflow_required": true,
    });
    let dyn_task = Arc::new(Mutex::new(task_doc.clone()));
    let dyn_task_c = dyn_task.clone();
    sessions.on_sql_fn("SELECT to_jsonb(t)", move |stmt| {
        if stmt.sql.contains("forge_agent.coding_reviews") {
            let rv = json!({
                "review_id": uid.to_string(),
                "attempt_id": attempt_id.to_string(),
                "status": "failed",
                "candidate_commit": "d".repeat(40),
                "infrastructure_retries": 0,
                "review_no": 1,
                "verification": {},
            });
            return Ok(crate::io_client::StatementResult::Rows(vec![
                FixtureRow::new().json("doc", rv).build(),
            ]));
        }
        if stmt.sql.contains("forge_agent.coding_workflows") {
            let doc = dyn_task_c.lock().unwrap().clone();
            let wf = json!({
                "workflow_id": uid.to_string(),
                "owner_id": "codex",
                "project_alias": "homelab",
                "enabled": true,
                "phase": if doc["mode"].as_str() == Some("plan") { "plan" } else { "code_review" },
                "root_task_id": uid.to_string(),
            });
            return Ok(crate::io_client::StatementResult::OptionalRow(Some(
                FixtureRow::new().json("doc", wf).build(),
            )));
        }
        if stmt.sql.contains("forge_agent.coding_workflow_actions") {
            let doc = dyn_task_c.lock().unwrap().clone();
            let phase = if doc["mode"].as_str() == Some("plan") {
                "plan"
            } else {
                "code_review"
            };
            let act = json!({
                "action_id": uid.to_string(),
                "workflow_id": uid.to_string(),
                "owner_id": "codex",
                "project_alias": "homelab",
                "kind": "decide",
                "status": "leased",
                "phase": phase,
            });
            return Ok(crate::io_client::StatementResult::OptionalRow(Some(
                FixtureRow::new().json("doc", act).build(),
            )));
        }
        let doc = dyn_task_c.lock().unwrap().clone();
        Ok(crate::io_client::StatementResult::OptionalRow(Some(
            FixtureRow::new().json("doc", doc).build(),
        )))
    });
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reviews",
        ScriptedReply::Rows(vec![review_row(uid, attempt_id, 2, json!([]))]),
    );
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reconciliation_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("receipt_id", uid)
            .text("workspace_digest", "ws-digest-1")
            .opt_timestamp("superseded_at", None)]),
    );
    sessions.on_sql(
        "SELECT enabled,phase FROM forge_agent.coding_workflows",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .bool("enabled", true)
            .text("phase", "code_review")]),
    );
    sessions.on_sql(
        "SELECT status,target_sha256,reviewer_task_id FROM forge_agent.coding_workflow_reviews",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("status", "reviewing")
            .opt_text("target_sha256", Some(&sha.clone()))
            .opt_uuid("reviewer_task_id", Some(uid))]),
    );
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_artifacts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("digest", &sha)
            .text("content", "plan")]),
    );
    sessions.on_sql(
        "AS allow",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("allow", true)]),
    );
    sessions.on_sql(
        "AS live",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("live", true)]),
    );
    sessions.on_sql(
        "AS exists_flag",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("exists_flag", true)]),
    );
    sessions.on_sql(
        "SELECT max(review_no)",
        ScriptedReply::Rows(vec![FixtureRow::new().opt_i32("latest", Some(1))]),
    );
    sessions.on_sql(
        "SELECT 1 FROM forge_agent.coding_workflow_actions",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("one", 1)]),
    );
    sessions.on_sql(
        "SELECT status,lease_token,lease_expires_at>clock_timestamp()",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("status", "leased")
            .opt_uuid("lease_token", Some(uid))
            .bool("valid", true)]),
    );

    let store = make_store(&sessions);
    let factory = PgWorkflowTxFactory::new(
        Arc::new(sessions.clone()),
        "codex".into(),
        vec!["homelab".into()],
    )
    .with_transitions(store)
    .unwrap();

    let actor = Actor::new(ActorKind::Coordinator, "forge-coordinator");
    let recipe = PinnedRecipe {
        version: 2,
        backend: "codex".into(),
        model: "gpt".into(),
        resource_profile: "forge-native".into(),
        mode: "implement".into(),
        policy_digest: Some(sha.clone()),
        digest: sha64('c'),
    };
    let plan_req = PlanDecideRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 2,
        plan_attempt_id: attempt_id,
        plan_sha256: sha.clone(),
        decision: PlanDecision::Resume,
        agent_profile: "codex".into(),
        idempotency_key: "wf-plan".into(),
        note: "go".into(),
        recipe_digest: sha64('c'),
        auto_repair: true,
        actor: actor.clone(),
        cause: None,
    };
    let rev_req = ReviewDecideRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 2,
        review_id: uid,
        decision: ReviewDecision::Approve,
        agent_profile: Some("codex".into()),
        note: "ok".into(),
        idempotency_key: "wf-rev".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: Some(sha64('c')),
        actor: actor.clone(),
    };
    let res_req = ResumeRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 2,
        idempotency_key: "wf-res".into(),
        agent_profile: "codex".into(),
        reconciliation_receipt_id: uid,
        note: "resume".into(),
        allowed_modes: vec!["implement".into()],
        recipe_digest: sha64('c'),
        actor: actor.clone(),
    };

    factory
        .run(false, &mut |tx| {
            // Plan transition
            *state.lock().unwrap() = ("plan".into(), "awaiting_review".into(), 2);
            *dyn_task.lock().unwrap() = plan_task_doc.clone();
            let auth_plan = BoundDelegatedAuthority::new(
                tx,
                &json!({"workflow_id": uid.to_string(), "phase": "plan", "policy_digest": sha}),
                &json!({"action_id": uid.to_string(), "kind": "decide", "lease_token": uid.to_string()}),
                &json!({
                    "workflow_review_id": uid.to_string(),
                    "source_task_id": uid.to_string(),
                    "target_kind": "plan",
                    "source_revision": 2,
                    "source_attempt_id": attempt_id.to_string(),
                    "source_result_sha256": sha,
                    "reviewer_task_id": uid.to_string(),
                    "reviewer_attempt_id": attempt_id.to_string(),
                    "reviewer_result_sha256": sha,
                }),
                &json!({"source_result_sha256": sha}),
            );
            tx.transition(WorkflowTransition::Plan {
                request: &plan_req,
                recipe: &recipe,
                authority: &auth_plan,
            })
            .unwrap();

            // Review transition
            *state.lock().unwrap() = ("implement".into(), "awaiting_review".into(), 2);
            *dyn_task.lock().unwrap() = task_doc.clone();
            let auth_code = BoundDelegatedAuthority::new(
                tx,
                &json!({"workflow_id": uid.to_string(), "phase": "code_review", "policy_digest": sha}),
                &json!({"action_id": uid.to_string(), "kind": "decide", "lease_token": uid.to_string()}),
                &json!({
                    "workflow_review_id": uid.to_string(),
                    "source_task_id": uid.to_string(),
                    "target_kind": "code",
                    "source_revision": 2,
                    "source_attempt_id": attempt_id.to_string(),
                    "source_result_sha256": sha,
                    "reviewer_task_id": uid.to_string(),
                    "reviewer_attempt_id": attempt_id.to_string(),
                    "reviewer_result_sha256": sha,
                }),
                &json!({"verdict": "approve", "candidate_commit": commit, "source_result_sha256": sha}),
            );
            tx.transition(WorkflowTransition::Review {
                request: &rev_req,
                recipe: &recipe,
                authority: &auth_code,
            })
            .unwrap();

            // ReviewPreparation transition
            let mut retry_req = rev_req.clone();
            retry_req.decision = ReviewDecision::RetryInfrastructure;
            retry_req.idempotency_key = "wf-prep".into();
            let prep_auth = BoundPreparationRetryAuthority {
                workflow_id: uid,
                task_id: uid,
                attempt_id,
                revision: 2,
                review_id: uid,
            };
            assert!(tx
                .transition(WorkflowTransition::ReviewPreparation {
                    request: &retry_req,
                    authority: &prep_auth,
                })
                .is_ok());

            // Resume arms (Corrected, NativeRetry, PlanLineage, Unstarted, PlanDirection, ProviderModel, BinaryPin)
            *state.lock().unwrap() = ("implement".into(), "needs_reconcile".into(), 2);
            let mut res_doc = task_doc.clone();
            res_doc["status"] = json!("needs_reconcile");
            *dyn_task.lock().unwrap() = res_doc;

            macro_rules! resume_arm {
                ($var:ident, $auth:expr) => {
                    let _ = tx.transition(WorkflowTransition::$var {
                        request: &res_req,
                        recipe: &recipe,
                        authority: &$auth,
                    });
                };
            }
            resume_arm!(ResumeCorrected, BoundReviewerCorrectionAuthority { workflow_id: uid, peer_id: uid, task_id: uid, attempt_id, revision: 2, target_sha256: sha.clone() });
            resume_arm!(ResumeNativeRetry, BoundNativeRetryAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2 });
            resume_arm!(ResumePlanLineage, BoundPlanLineageAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2 });
            resume_arm!(ResumeUnstarted, BoundUnstartedPlanAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2 });
            resume_arm!(ResumePlanDirection, BoundPlanDirectionAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2, review_id: Some(uid) });
            resume_arm!(ResumeProviderModel, BoundProviderModelAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2 });
            resume_arm!(ResumeBinaryPin, BoundBinaryPinAuthority { workflow_id: uid, task_id: uid, attempt_id, revision: 2 });

            // Handoff transition
            let mut q_doc = task_doc.clone();
            q_doc["status"] = json!("quota_blocked");
            *dyn_task.lock().unwrap() = q_doc;
            let cmd = AuthorHandoff::new("homelab", uid, 2, Some(attempt_id), attempt_id).unwrap();
            let hand_auth = BoundAuthorHandoffAuthority {
                workflow_id: uid,
                task_id: uid,
                source_attempt_id: Some(attempt_id),
                revision: 2,
                source_status: "quota_blocked".into(),
                target_profile: "codex".into(),
                recipe_digest: sha64('c'),
                workspace_digest: Some("ws-digest-1".into()),
            };
            assert!(tx
                .transition(WorkflowTransition::Handoff {
                    command: &cmd,
                    target_profile: "codex",
                    recipe: &recipe,
                    workspace_digest: Some("ws-digest-1"),
                    authority: &hand_auth,
                })
                .is_ok());

            Ok(Value::Null)
        })
        .unwrap();
}
