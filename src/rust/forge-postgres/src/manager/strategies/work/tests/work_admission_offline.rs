//! Offline ScriptedSessionProvider tests for WorkAdmissionPort:
//! submit, submit_replay, cancel, accept, resume (PgResumePort),
//! control_replay, policy_identity, and policy_drifted.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::Utc;
use forge_work::work_actors::{Actor, ActorKind, Cause};
use forge_work::work_requests::{
    AcceptRequest, CancelRequest, DeliveryAdmission, ResumeRequest, SubmitRequest,
};
use forge_work::WorkAdmissionPort;
use serde_json::json;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn sha64(c: char) -> String {
    std::iter::repeat(c).take(64).collect()
}

fn sha40(c: char) -> String {
    std::iter::repeat(c).take(40).collect()
}

fn store(sessions: &ScriptedSessionProvider) -> PgWorkStore {
    PgWorkStore::new(
        Arc::new(sessions.clone()),
        "codex",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
}

fn summary_row(uid: Uuid, mode: &str, status: &str, rev: i64) -> FixtureRow {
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
        .opt_text("title", Some("Admission task"))
        .bool("workflow_required", false)
        .opt_text("workflow_phase", None)
}

fn install_common(sessions: &ScriptedSessionProvider, uid: Uuid, attempt_id: Uuid) {
    let impl_recipe =
        json!({"version": 2, "backend": "codex", "model": "gpt", "mode": "implement"});
    sessions.on_sql("INSERT INTO ", ScriptedReply::Affected(1));
    sessions.on_sql("UPDATE ", ScriptedReply::Affected(1));
    sessions.on_sql(
        "SELECT event_id FROM forge_agent.coding_events",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("event_id", uid)]),
    );
    sessions.on_sql(
        "SELECT t.id, t.correlation_id",
        ScriptedReply::Rows(vec![summary_row(uid, "implement", "queued", 1)]),
    );
    sessions.on_sql(
        "SELECT pinned_recipe FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().json("pinned_recipe", impl_recipe)]),
    );
    sessions.on_sql(
        "SELECT count(*) AS pending FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("pending", 0)]),
    );
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT t.intent_digest, e.payload AS receipt_json",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "coding_identity_register",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("identity_id", uid)
            .i32("generation", 1)]),
    );
    sessions.on_sql(
        "SELECT to_regprocedure('forge_agent.coding_identity_register",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ready", true)]),
    );
    sessions.on_sql(
        "RETURNING workflow_id",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("workflow_id", uid)]),
    );
    sessions.on_sql(
        "RETURNING revision",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("revision", 2)]),
    );
    sessions.on_sql(
        "SELECT 1 FROM forge_agent.coding_publications",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "status IN ('published','failed')",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("one", 1)]),
    );
    let _ = attempt_id;
}

#[test]
fn submit_and_submit_replay_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    install_common(&sessions, uid, attempt_id);
    sessions.on_sql(
        "finish_receipt->'receipt'->>'merge_commit'",
        ScriptedReply::Rows(vec![FixtureRow::new().text("head", sha40('a'))]),
    );
    sessions.on_sql(
        "FOR SHARE",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("found", 1)]),
    );

    let st = store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");
    let snap = json!({"policy_digest": sha64('p'), "version": 1});
    let mut req = SubmitRequest {
        workflow_policy_id: Some(uid),
        delivery_admission: None,
        project_alias: "homelab".into(),
        base_revision: sha40('a'),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        recipe_digest: sha64('c'),
        prompt: "Implement feature X\nDetails".into(),
        acceptance_criteria: "Tests pass".into(),
        idempotency_key: "sub-1".into(),
        auto_repair: false,
        workflow_policy_digest: Some(sha64('p')),
        workflow_snapshot: Some(snap.clone()),
        actor: actor.clone(),
        task_kind: "defect".into(),
        defect: Some(json!({
            "severity": "high",
            "summary": "Details of the defect",
            "location": {
                "repo_path": "src/lib.rs",
                "function": "run",
                "commit": sha40('a'),
            },
            "observed_behavior": "crashed",
            "expected_behavior": "succeeds",
            "evidence": "test log line 1",
            "discovering_task_id": uid.to_string(),
            "discovering_workflow_id": uid.to_string(),
        })),
    };
    let out = st.submit(&req).unwrap();
    assert!(!out.replayed);
    assert!(st.submit_replay(&req).unwrap().is_none());

    // Delivery repair admission path with delivery_enabled = true
    sessions.on_sql(
        "delivery_project_head",
        ScriptedReply::json_col(json!({"commit_sha": sha40('a')})),
    );
    sessions.on_sql(
        "delivery_repair_admit",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ok", true)]),
    );
    sessions.on_sql(
        "delivery_repair_bind",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ok", true)]),
    );
    let st_del = store(&sessions).with_delivery_enabled(true);
    let mut del_req = req.clone();
    del_req.task_kind = "feature".into();
    del_req.defect = None;
    del_req.delivery_admission = Some(DeliveryAdmission {
        operation_id: uid,
        generation: 1,
        lease_token: uid,
    });
    assert!(!st_del.submit(&del_req).unwrap().replayed);

    // Base stale error
    sessions.on_sql(
        "delivery_project_head",
        ScriptedReply::json_col(json!({"commit_sha": sha40('z')})),
    );
    assert!(st_del.submit(&del_req).is_err());

    // Delivery denied when delivery_enabled is false
    assert!(st.submit(&del_req).is_err());

    // Submit replay hit & idempotency conflict
    sessions.on_sql(
        "SELECT w.policy_digest,i.workflow_policy_id",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("policy_digest", sha64('p'))
            .opt_uuid("workflow_policy_id", Some(uid))]),
    );
    let recorded_out = st.submit(&req).unwrap();
    assert!(!recorded_out.replayed); // now test replay row
    sessions.on_sql(
        "SELECT t.intent_digest, e.payload AS receipt_json",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("intent_digest", sha64('0'))
            .json(
                "receipt_json",
                json!({"task_id": uid.to_string(), "revision": 1}),
            )]),
    );
    assert!(st.submit_replay(&req).is_err());

    // Queue full
    sessions.on_sql(
        "SELECT t.intent_digest, e.payload AS receipt_json",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT count(*) AS pending FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("pending", 10)]),
    );
    assert!(st.submit(&req).is_err());

    // Missing workflow snapshot when policy digest supplied
    sessions.on_sql(
        "SELECT count(*) AS pending FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("pending", 0)]),
    );
    req.workflow_snapshot = None;
    assert!(st.submit(&req).is_err());
}

#[test]
fn cancel_and_accept_and_policy_identity_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    install_common(&sessions, uid, attempt_id);

    sessions.on_sql("AND action='cancel'", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "coding_workflow_cancel",
        ScriptedReply::json_col(json!({"revision": 2, "status": "cancelled"})),
    );

    let st = store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");
    let cancel_req = CancelRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        idempotency_key: "can-1".into(),
        actor: actor.clone(),
        cause: Some(Cause::OperatorRequest),
    };
    assert!(!st.cancel(&cancel_req).unwrap().replayed);

    // Replay flag true
    sessions.on_sql(
        "AND action='cancel'",
        ScriptedReply::Rows(vec![FixtureRow::new().i32("one", 1)]),
    );
    assert!(st.cancel(&cancel_req).unwrap().replayed);

    // Cancel error JSON mappings (not_found, invalid_request, conflict) & invalid rev
    for err in ["not_found", "invalid_request", "conflict"] {
        sessions.on_sql(
            "coding_workflow_cancel",
            ScriptedReply::json_col(json!({"error": err})),
        );
        assert!(st.cancel(&cancel_req).is_err());
    }
    let mut bad_cancel = cancel_req.clone();
    bad_cancel.expected_revision = 0;
    assert!(st.cancel(&bad_cancel).is_err());

    // Accept flow (success, replay, not_reviewable when not hosted_green, publication_busy)
    let task_state = Arc::new(Mutex::new((
        "implement".to_string(),
        "awaiting_review".to_string(),
        1i64,
    )));
    let ts_clone = task_state.clone();
    sessions.on_sql_fn(
        "SELECT id, correlation_id, project_alias, base_revision, mode, status, revision, latest_attempt_id, plan_decision_id, review_required, workflow_required FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",
        move |_| {
            let (mode, status, rev) = ts_clone.lock().unwrap().clone();
            Ok(crate::io_client::StatementResult::Rows(vec![
                FixtureRow::new()
                    .uuid("id", uid)
                    .uuid("correlation_id", uid)
                    .text("project_alias", "homelab")
                    .text("status", status)
                    .text("mode", mode)
                    .opt_uuid("plan_decision_id", Some(uid))
                    .i64("revision", rev)
                    .opt_uuid("latest_attempt_id", Some(attempt_id))
                    .bool("review_required", true)
                    .bool("workflow_required", false)
                    .text("base_revision", sha40('a'))
                    .build(),
            ]))
        },
    );
    sessions.on_sql(
        "SELECT phase, reservation_active, published_at, result_sha256 FROM forge_agent.coding_attempts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("phase", "stopped")
            .bool("reservation_active", false)
            .opt_timestamp("published_at", Some(Utc::now()))
            .opt_text("result_sha256", Some(&sha64('b')))]),
    );
    sessions.on_sql(
        "coding_hosted_checks",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_bool("required_green", Some(true))
        ]),
    );

    let accept_req = AcceptRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        idempotency_key: "acc-1".into(),
        review_note: "lgtm".into(),
        actor: actor.clone(),
    };
    assert!(!st.accept(&accept_req).unwrap().replayed);

    // Not green -> rejected
    sessions.on_sql(
        "coding_hosted_checks",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_bool("required_green", Some(false))
        ]),
    );
    assert!(st.accept(&accept_req).is_err());
    sessions.on_sql(
        "coding_hosted_checks",
        ScriptedReply::Rows(vec![
            FixtureRow::new().opt_bool("required_green", Some(true))
        ]),
    );

    // Accept replay
    let acc_intent = crate::work_common::intent_digest(&json!({
        "action": "accept",
        "project_alias": accept_req.project_alias,
        "task_id": accept_req.task_id.to_string(),
        "expected_revision": accept_req.expected_revision,
        "review_note": accept_req.review_note,
    }));
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "accept")
            .text("intent_digest", &acc_intent)
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(st.accept(&accept_req).unwrap().replayed);

    // Policy identity & policy_drifted
    let snap = json!({"policy_digest": sha64('p'), "rules": {"a": 1}});
    let pid = st
        .policy_identity("homelab", "workflow_policy", &snap)
        .unwrap();
    assert_eq!(pid.kind, "workflow_policy");
    assert_eq!(pid.digest, sha64('p'));

    sessions.on_sql(
        "SELECT c.document FROM forge_agent.coding_task_identities",
        ScriptedReply::Rows(vec![
            FixtureRow::new().json("document", json!({"rules": {"a": 1}}))
        ]),
    );
    assert!(!st.policy_drifted(uid, &snap).unwrap());
    sessions.on_sql(
        "SELECT c.document FROM forge_agent.coding_task_identities",
        ScriptedReply::Rows(vec![
            FixtureRow::new().json("document", json!({"rules": {"a": 2}}))
        ]),
    );
    assert!(st.policy_drifted(uid, &snap).unwrap());
    sessions.on_sql(
        "SELECT to_regprocedure('forge_agent.coding_identity_register",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ready", false)]),
    );
    assert!(!st.policy_drifted(uid, &snap).unwrap());
    assert!(st
        .policy_identity("homelab", "workflow_policy", &snap)
        .is_err());
}

#[test]
fn resume_and_control_replay_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    install_common(&sessions, uid, attempt_id);

    let rev_state = Arc::new(Mutex::new((1i64, "needs_reconcile".to_string())));
    let rs = rev_state.clone();
    sessions.on_sql_fn(
        "SELECT id, correlation_id, project_alias, base_revision, mode, status",
        move |_| {
            let (rev, status) = rs.lock().unwrap().clone();
            Ok(crate::io_client::StatementResult::Rows(vec![
                FixtureRow::new()
                    .uuid("id", uid)
                    .uuid("correlation_id", uid)
                    .text("project_alias", "homelab")
                    .text("base_revision", sha40('a'))
                    .text("mode", "implement")
                    .text("status", status)
                    .i64("revision", rev)
                    .opt_uuid("latest_attempt_id", Some(attempt_id))
                    .opt_uuid("plan_decision_id", None)
                    .bool("review_required", true)
                    .bool("workflow_required", false)
                    .opt_uuid("workflow_id", None)
                    .build(),
            ]))
        },
    );
    sessions.on_sql(
        "SELECT review_id,attempt_id,status,reason,candidate_commit FROM forge_agent.coding_reviews",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT receipt_id, attempt_id, task_revision, workspace_digest FROM forge_agent.coding_reconciliation_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("receipt_id", uid)
            .uuid("attempt_id", attempt_id)
            .i64("task_revision", 1)
            .text("workspace_digest", "ws-1")]),
    );
    sessions.on_sql(
        "AS attempt_stopped FROM forge_agent.coding_attempts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .i64("reserved", 0)
            .opt_bool("attempt_stopped", Some(true))]),
    );

    let st = store(&sessions);
    let actor = Actor::new(ActorKind::Operator, "leonardo");
    let res_req = ResumeRequest {
        project_alias: "homelab".into(),
        task_id: uid,
        expected_revision: 1,
        idempotency_key: "res-1".into(),
        agent_profile: "codex".into(),
        reconciliation_receipt_id: uid,
        note: "continue".into(),
        allowed_modes: vec!["implement".into()],
        recipe_digest: sha64('c'),
        actor: actor.clone(),
    };
    let out = st.resume(&res_req).unwrap();
    assert!(!out.replayed);

    // Replay hit
    let res_intent = forge_work::control_replay::resume(&res_req).intent_digest;
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "resume")
            .text("intent_digest", &res_intent)
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(st.resume(&res_req).unwrap().replayed);
    sessions.on_sql(
        "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![]),
    );

    // Rejections: non-resumable status, stale reconciliation, reservation active, disallowed mode
    *rev_state.lock().unwrap() = (1, "running".into());
    assert!(st.resume(&res_req).is_err());
    *rev_state.lock().unwrap() = (2, "needs_reconcile".into());
    let mut r2 = res_req.clone();
    r2.expected_revision = 2;
    assert!(st.resume(&r2).is_err()); // stale_reconciliation (task_revision 1 != 2)
    *rev_state.lock().unwrap() = (1, "needs_reconcile".into());
    let mut bad_mode = res_req.clone();
    bad_mode.allowed_modes = vec!["plan".into()];
    assert!(st.resume(&bad_mode).is_err());

    // control_replay action
    let _ = actor;
    sessions.on_sql(
        "SELECT mode FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().text("mode", "implement"))),
    );
    sessions.on_sql(
        "SELECT action,intent_digest,receipt_json FROM forge_agent.coding_control_receipts",
        ScriptedReply::Rows(vec![]),
    );
    let cr_req = forge_work::control_replay::resume(&res_req);
    assert!(st.control_replay(&cr_req).unwrap().is_none());
}
