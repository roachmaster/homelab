//! Offline ScriptedSessionProvider tests for core DAOs:
//! work_submission, work_repair, work_rows, work_read_scope,
//! work_receipt_replay, work_transition, catalog, and projection modules.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::dao::catalog::{
    branch_rows, delivery_head, delivery_projection, identity_ready, merged_projects,
    register_identity, worker_readiness, CatalogDao,
};
use crate::dao::projection::work_projection::{native_workflow, retry};
use crate::dao::projection::work_projection_cicd::{correlation, TaskBinding};
use crate::dao::projection::work_projection_review::{review, ReviewBinding};
use crate::dao::strategies::work_repair::{RepairDao, SourceReview};
use crate::dao::strategies::work_submission::{DefectReference, QueuedTask, SubmissionDao};
use crate::dao::work_read_scope::list_scope;
use crate::dao::work_receipt_replay::lookup;
use crate::dao::work_rows::{
    filed_defects, insert_event, outcome_for, pinned_recipe_for, summary, EventOptions,
};
use crate::dao::work_transition::{require, Operation, Target, ValidatedTransition};
use crate::work_common::run_tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::Utc;
use forge_work::control_replay::{ControlReplayAction, ControlReplayRequest};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_requests::{DeliveryAdmission, SubmitRequest};
use serde_json::json;
use std::sync::Arc;
use tokio_postgres::types::Type;
use uuid::Uuid;

fn work_store(sessions: &ScriptedSessionProvider) -> PgWorkStore {
    PgWorkStore::new(
        Arc::new(sessions.clone()),
        "codex",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
}

#[test]
fn submission_and_repair_daos_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    sessions.on_sql("INSERT INTO ", ScriptedReply::Affected(1));
    sessions.on_sql("UPDATE ", ScriptedReply::Affected(1));
    let store = work_store(&sessions);
    let uid = Uuid::new_v4();
    let sha64 = "a".repeat(64);
    let sha40 = "b".repeat(40);
    let req = SubmitRequest {
        project_alias: "homelab".into(),
        base_revision: sha40.clone(),
        mode: "plan".into(),
        agent_profile: "codex".into(),
        prompt: "p".into(),
        acceptance_criteria: "ac".into(),
        idempotency_key: "k1".into(),
        auto_repair: false,
        workflow_policy_digest: Some(sha64.clone()),
        workflow_policy_id: Some(uid),
        recipe_digest: sha64.clone(),
        workflow_snapshot: Some(json!({})),
        task_kind: "feature".into(),
        defect: None,
        delivery_admission: None,
        actor: Actor::new(ActorKind::Operator, "leonardo"),
    };
    let dao = SubmissionDao::new("codex", &req);

    run_tx(&store, |tx| {
        sessions.on_sql(
            "SELECT t.intent_digest, e.payload AS receipt_json",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .text("intent_digest", &sha64)
                .json("receipt_json", json!({"revision": 1}))]),
        );
        assert!(dao.recorded_receipt(tx)?.is_some());

        sessions.on_sql(
            "SELECT w.policy_digest,i.workflow_policy_id",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .text("policy_digest", &sha64)
                .opt_uuid("workflow_policy_id", Some(uid))]),
        );
        assert_eq!(dao.frozen_policy(tx)?, Some((sha64.clone(), Some(uid))));

        sessions.on_sql(
            "SELECT count(*) AS pending",
            ScriptedReply::Rows(vec![FixtureRow::new().i64("pending", 2)]),
        );
        assert_eq!(dao.pending_count(tx)?, 2);

        let adm = DeliveryAdmission {
            operation_id: uid,
            generation: 1,
            lease_token: uid,
        };
        sessions.on_sql(
            "delivery_repair_admit",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("ok", true)]),
        );
        assert!(dao.admit_delivery_repair(tx, &adm, &sha64)?);

        sessions.on_sql(
            "delivery_project_head",
            ScriptedReply::json_col(json!({"commit_sha": sha40})),
        );
        assert_eq!(dao.delivery_head(tx)?, Some(sha40.clone()));

        sessions.on_sql(
            "finish_receipt->'receipt'->>'merge_commit'",
            ScriptedReply::Rows(vec![FixtureRow::new().text("head", &sha40)]),
        );
        assert_eq!(dao.merged_workflow_head(tx)?, Some(sha40.clone()));

        sessions.on_sql(
            "FOR SHARE",
            ScriptedReply::Rows(vec![FixtureRow::new().i32("found", 1)]),
        );
        for dref in [
            DefectReference::Task,
            DefectReference::NativeWorkflow,
            DefectReference::ExternalWorkflow,
        ] {
            assert!(dao.defect_reference_exists(tx, dref, uid)?);
        }

        dao.insert_task(
            tx,
            QueuedTask {
                id: uid,
                title: "title",
                intent: &sha64,
                recipe: &json!({}),
                auto_repair: false,
                review_required: true,
            },
        )?;
        dao.save_defect(tx, uid, &Some(json!({"severity": "high"})))?;

        sessions.on_sql(
            "RETURNING workflow_id",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("workflow_id", uid)]),
        );
        assert_eq!(dao.insert_workflow(tx, uid, &sha64, &json!({}))?, uid);

        sessions.on_sql(
            "to_regprocedure",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("ready", true)]),
        );
        assert!(dao.identity_ready(tx)?);

        sessions.on_sql(
            "coding_identity_register",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .uuid("identity_id", uid)
                .i32("generation", 1)]),
        );
        assert_eq!(
            dao.register_identity(tx, "workflow", "sub", &json!({}), &sha64)?,
            uid
        );
        dao.save_identities(tx, uid, uid, Some(uid), Some(uid))?;

        sessions.on_sql(
            "delivery_repair_bind",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("ok", true)]),
        );
        assert!(dao.bind_delivery_repair(tx, &adm, uid, &json!({}))?);

        // RepairDao
        let repair = RepairDao::new("codex", "homelab", uid);
        sessions.on_sql(
            "FROM forge_agent.coding_reviews",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("review_id", uid)]),
        );
        assert!(repair.candidate_review(tx, &sha40)?.is_some());
        assert!(repair.has_pending_source_review(tx)?);
        let _ = repair.publication_review(tx, uid)?;

        sessions.on_sql(
            "SELECT agent_profile, pinned_recipe, recipe_digest",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .text("agent_profile", "codex")
                .json("pinned_recipe", json!({}))
                .text("recipe_digest", &sha64)]),
        );
        let pin = repair.original_pin(tx)?;
        assert_eq!(pin.profile, "codex");
        repair.set_pin(tx, "codex", &json!({}), &sha64)?;

        sessions.on_sql(
            "coding_make_feedback",
            ScriptedReply::Rows(vec![FixtureRow::new().text("feedback_id", uid.to_string())]),
        );
        assert_eq!(repair.make_feedback(tx, uid, "note", &json!([]))?, uid);

        sessions.on_sql(
            "coding_schedule_repair",
            ScriptedReply::Rows(vec![
                FixtureRow::new().text("repair_task_id", uid.to_string())
            ]),
        );
        assert_eq!(repair.schedule_repair(tx, uid, uid)?, uid.to_string());

        sessions.on_sql(
            "FROM forge_agent.coding_attempts",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("attempt_id", uid)]),
        );
        assert!(repair.source_attempt(tx, uid)?.is_some());

        sessions.on_sql(
            "FROM forge_agent.coding_reconciliation_receipts",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("receipt_id", uid)]),
        );
        assert!(repair.reconciliation_receipt(tx, uid)?.is_some());

        sessions.on_sql(
            "FROM forge_agent.coding_publications",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("publication_id", uid)]),
        );
        assert!(repair.latest_publication(tx)?.is_some());
        assert!(repair.lock_publication(tx, uid)?.is_some());

        sessions.on_sql(
            "RETURNING review_id",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("review_id", uid)]),
        );
        assert_eq!(
            repair.insert_source_review(
                tx,
                SourceReview {
                    attempt: uid,
                    plan_decision: Some(uid),
                    reconciliation_receipt: uid,
                    base_revision: &sha40,
                    workspace: &sha64,
                    result_sha: &sha64,
                    source_revision: 1,
                    candidate: &sha40,
                    note: "n",
                    findings: &json!([]),
                    authorization: &json!({}),
                    target_publication: Some(uid),
                    source_publication: None,
                    root_task: uid,
                }
            )?,
            uid
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn work_rows_read_scope_replay_transition_catalog_and_projections_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    sessions.on_sql("INSERT INTO ", ScriptedReply::Affected(1));
    sessions.on_sql("UPDATE ", ScriptedReply::Affected(1));
    let store = work_store(&sessions);
    let uid = Uuid::new_v4();
    let sha64 = "a".repeat(64);
    let sha40 = "b".repeat(40);
    let now = Utc::now();
    let actor = Actor::new(ActorKind::Operator, "leonardo");

    let task_row = || {
        FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", uid)
            .text("project_alias", "homelab")
            .text("base_revision", &sha40)
            .text("mode", "plan")
            .text("agent_profile", "codex")
            .text("recipe_digest", &sha64)
            .text("status", "awaiting_review")
            .i64("revision", 2)
            .timestamp("created_at", now)
            .text("title", "Title")
            .text("task_kind", "feature")
            .null("defect", Type::JSONB)
            .bool("workflow_required", true)
            .text("workflow_phase", "plan")
            .timestamp("list_updated_at", now)
            .bool("workflow_enabled", true)
            .null("delivery", Type::JSONB)
            .opt_uuid("workflow_id", Some(uid))
    };

    assert_eq!(summary(&task_row().build()).unwrap().task_id, uid);

    run_tx(&store, |tx| {
        sessions.on_sql(
            "task_kind='defect'",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .uuid("task_id", uid)
                .opt_text("title", Some("Bug"))
                .opt_text("severity", Some("high"))]),
        );
        assert_eq!(filed_defects(tx, &store, "homelab", uid, Some(uid))?.len(), 1);

        insert_event(
            tx,
            "codex",
            "homelab",
            uid,
            "checkpoint",
            json!({"revision": 2}),
            EventOptions {
                actor: &actor,
                cause: Some("test"),
                first: false,
            },
        )?;

        sessions.on_sql(
            "FROM forge_agent.coding_tasks t LEFT JOIN forge_agent.coding_workflows w",
            ScriptedReply::Rows(vec![task_row()]),
        );
        sessions.on_sql(
            "SELECT event_id FROM forge_agent.coding_events",
            ScriptedReply::Rows(vec![FixtureRow::new().uuid("event_id", uid)]),
        );
        assert_eq!(outcome_for(tx, "codex", "homelab", uid, 2, true)?.receipt_id, uid);

        sessions.on_sql(
            "SELECT pinned_recipe",
            ScriptedReply::Rows(vec![FixtureRow::new().json("pinned_recipe", json!({"version": 2}))]),
        );
        assert!(pinned_recipe_for(tx, &store, "homelab", &sha64)?.is_some());

        // ValidatedTransition permit check & mismatch rejection
        let target = Target {
            project: "homelab",
            task: uid,
            revision: 2,
            workflow_required: true,
        };
        let recipe = PinnedRecipe {
            version: 2,
            backend: "codex".into(),
            model: "gpt".into(),
            resource_profile: "forge-native".into(),
            mode: "plan".into(),
            policy_digest: Some(sha64.clone()),
            digest: sha64.clone(),
        };
        let permit = ValidatedTransition::bind(tx, &store, &target, Operation::Resume)
            .with_recipe(&recipe)
            .with_attestation(json!({"ok": true}))
            .with_plan_direction(Some(uid), uid);
        assert!(permit.recipe(&sha64, "plan").is_ok());
        assert!(permit.attestation().is_some());
        assert_eq!(permit.review_exception(), Some((uid, uid)));
        require(tx, &store, target, Operation::Resume, Some(&permit))?;
        assert!(require(
            tx,
            &store,
            Target {
                project: "homelab",
                task: uid,
                revision: 99,
                workflow_required: true,
            },
            Operation::Resume,
            Some(&permit),
        )
        .is_err());

        // Projection: retry + native_workflow + correlation + review
        sessions.on_sql("retry_event_project", ScriptedReply::json_col(json!({"status": "open", "used": 1, "limit": 5})));
        let r = retry(tx, &store, "homelab", uid, Some(uid))?;
        assert!(r.is_some());

        sessions.on_sql(
            "forge_agent.coding_workflows w LEFT JOIN",
            ScriptedReply::json_col(json!({
                "root_task_id": uid.to_string(),
                "policy_digest": sha64,
                "phase": "implement",
                "plan_revisions": 1,
                "code_revisions": 0,
                "escalation_reason": "",
                "snapshot": {"author_profile": "codex", "reviewer_profile": "codex", "max_plan_revisions": 5, "max_code_revisions": 5}
            })),
        );
        sessions.on_sql(
            "coding_workflow_author_handoff",
            ScriptedReply::json_col(json!({"intent": {"effective_snapshot": {"author_profile": "codex", "reviewer_profile": "codex", "max_plan_revisions": 20, "max_code_revisions": 20}}})),
        );
        sessions.on_sql(
            "SELECT payload FROM forge_agent.coding_events",
            ScriptedReply::json_col(json!({"max_plan_revisions": 20, "max_code_revisions": 20})),
        );
        assert!(native_workflow(tx, &store, "homelab", Some(uid), r.as_ref())?.is_some());

        sessions.on_sql(
            "to_regclass",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("b", false)]),
        );
        sessions.on_sql(
            "coding_tasks WHERE owner_id = $1 AND project_alias = $2 AND (correlation_id",
            ScriptedReply::Rows(vec![]),
        );
        sessions.on_sql(
            "extract(epoch FROM clock_timestamp())",
            ScriptedReply::Rows(vec![FixtureRow::new().f64("now", 1000.0)]),
        );
        let _ = correlation(
            tx,
            &store,
            TaskBinding {
                project: "homelab",
                task: uid,
                correlation: uid,
                workflow: Some(uid),
                repair_root: None,
                profile: "codex",
                status: "awaiting_review",
            },
            None,
        )?;

        sessions.on_sql(
            "SELECT review_required,auto_repair,parent_task_id",
            ScriptedReply::Rows(vec![FixtureRow::new().json(
                "value",
                json!({"review_required": true, "auto_repair": false, "parent_task_id": null}),
            )]),
        );
        sessions.on_sql(
            "SELECT r.*, coalesce",
            ScriptedReply::Rows(vec![FixtureRow::new().json(
                "value",
                json!({
                    "review_id": uid.to_string(),
                    "status": "awaiting_review",
                    "phase": "hosted",
                    "findings": [],
                    "verified_finding_ids": [],
                    "owner_decision": {"verified_finding_ids": []},
                    "verification": {"checks_passed": true, "toolchain": "rust", "hosted_status": "passed"},
                    "candidate_commit": sha40,
                    "workspace_digest": sha64,
                    "gate_manifest_sha256": sha64,
                    "round": 1,
                    "max_rounds": 20,
                    "attempt_id": uid.to_string(),
                    "reason": "",
                }),
            )]),
        );
        sessions.on_sql(
            "SELECT h.required_green",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("required_green", true)]),
        );
        sessions.on_sql(
            "jenkins_events WHERE owner_id=$1",
            ScriptedReply::Rows(vec![]),
        );
        assert!(review(
            tx,
            &store,
            ReviewBinding {
                project: "homelab",
                task: uid,
                status: "awaiting_review",
                attempt: Some(uid),
                retry: r.as_ref(),
            },
        )?
        .is_some());
        Ok(())
    })
    .unwrap();

    // work_receipt_replay::lookup
    sessions.on_sql(
        "SELECT mode FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new().text("mode", "plan")]),
    );
    sessions.on_sql(
        "SELECT action,intent_digest,receipt_json",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("action", "resume")
            .text("intent_digest", &sha64)
            .json("receipt_json", json!({"revision": 2}))]),
    );
    assert!(lookup(
        &store,
        &ControlReplayRequest {
            project_alias: "homelab".into(),
            task_id: uid,
            expected_revision: 1,
            action: ControlReplayAction::Resume,
            idempotency_key: "k1".into(),
            intent_digest: sha64.clone(),
            allowed_modes: Some(vec!["plan".into()]),
        },
    )
    .unwrap()
    .is_some());

    // work_read_scope::list_scope
    sessions.on_sql(
        "jsonb_build_object('active'",
        ScriptedReply::json_col(json!({"active": 1, "attention": 0, "history": 0, "all": 1})),
    );
    sessions.on_sql(
        "SELECT id, list_updated_at FROM classified",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .timestamp("list_updated_at", now)]),
    );
    sessions.on_sql(
        "SELECT * FROM classified WHERE",
        ScriptedReply::Rows(vec![task_row()]),
    );
    sessions.on_sql(
        "SELECT EXISTS(SELECT FROM forge_agent.coding_reviews",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", false)]),
    );
    sessions.on_sql(
        "coding_workflows WHERE owner_id=$1",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3",
        ScriptedReply::Rows(vec![]),
    );
    let page = list_scope(&store, "homelab", "all", 10, Some(uid), None, false).unwrap();
    assert_eq!(page.items.len(), 1);

    // CatalogDao helpers
    let cat_dao = CatalogDao::new(Arc::new(sessions.clone()));
    sessions.on_sql(
        "catalogue($1)",
        ScriptedReply::json_col(json!({"ready": true})),
    );
    assert!(cat_dao.external_readiness("codex").unwrap().is_some());
    run_tx(&store, |tx| {
        sessions.on_sql(
            "FROM forge_agent.coding_worker_readiness",
            ScriptedReply::Rows(vec![]),
        );
        assert!(worker_readiness(tx, "codex", 90.0)?.is_empty());
        sessions.on_sql("DISTINCT ON (a.project_alias)", ScriptedReply::Rows(vec![]));
        assert!(merged_projects(tx, "codex")?.is_empty());
        sessions.on_sql(
            "delivery_project_head",
            ScriptedReply::json_col(json!({"commit_sha": sha40})),
        );
        assert!(delivery_head(tx, "homelab")?.is_some());
        sessions.on_sql(
            "delivery_retry_projection",
            ScriptedReply::json_col(json!({"k": 1})),
        );
        assert!(delivery_projection(tx, "homelab", true)?.is_some());
        sessions.on_sql(
            "to_regclass('forge_agent.agent_branch_state')",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("has_table", false)]),
        );
        assert!(branch_rows(tx, "codex", &["homelab".into()])?.is_empty());
        sessions.on_sql(
            "to_regprocedure",
            ScriptedReply::Rows(vec![FixtureRow::new().bool("ready", true)]),
        );
        assert!(identity_ready(tx)?);
        sessions.on_sql(
            "coding_identity_register",
            ScriptedReply::Rows(vec![FixtureRow::new()
                .uuid("identity_id", uid)
                .i32("generation", 1)]),
        );
        assert!(
            register_identity(tx, "codex", "homelab", "workflow", "s", &json!({}), &sha64)?
                .is_some()
        );
        Ok(())
    })
    .unwrap();
}
