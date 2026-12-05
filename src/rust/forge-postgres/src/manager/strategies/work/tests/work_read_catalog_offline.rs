//! Offline ScriptedSessionProvider tests for WorkReadPort (get, list_tasks,
//! events, result, cicd_stage_log), PgWorkCatalog, PgPolicyIdentity, and workspace_store.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::dao::catalog::CatalogDao;
use crate::dao::WorkflowTransactions;
use crate::manager::strategies::work::work_catalog::{PgPolicyIdentity, PgWorkCatalog};
use crate::manager::strategies::work::work_read_cicd::{self, LogPage};
use crate::work_store::{PgWorkStore, ReviewPolicy};
use crate::workspace_store::dispatch_with;
use chrono::Utc;
use forge_work::work_api::{PolicyIdentityPort, WorkCatalogPort};
use forge_work::work_config::parse_work_config;
use forge_work::WorkReadPort;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

fn sha64_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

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
    .with_delivery_enabled(true)
}

#[test]
fn work_read_get_list_events_result_and_cicd_stage_log_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let cid = Uuid::new_v4();
    let now = Utc::now();

    // Shared projection empty/minimal defaults
    sessions.on_sql(
        "defect->>'discovering_task_id'",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT forge_agent.retry_event_project",
        ScriptedReply::json_col(json!({"status": "open", "used": 1, "limit": 5})),
    );
    sessions.on_sql(
        "forge_agent.coding_workflows w LEFT JOIN",
        ScriptedReply::json_col(json!({
            "root_task_id": uid.to_string(),
            "policy_digest": sha64('p'),
            "phase": "implement",
            "plan_revisions": 1,
            "code_revisions": 0,
            "escalation_reason": "",
            "snapshot": {"author_profile": "codex", "reviewer_profile": "codex", "max_plan_revisions": 5, "max_code_revisions": 5}
        })),
    );
    sessions.on_sql(
        "coding_workflow_author_handoff",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT payload FROM forge_agent.coding_events",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT review_required,auto_repair,parent_task_id",
        ScriptedReply::Rows(vec![FixtureRow::new().json(
            "value",
            json!({"review_required": false, "auto_repair": false, "parent_task_id": null}),
        )]),
    );
    sessions.on_sql("SELECT r.*, coalesce", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "SELECT EXISTS(SELECT FROM forge_agent.coding_reviews",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", false)]),
    );
    sessions.on_sql(
        "to_regclass",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", false)]),
    );
    sessions.on_sql(
        "extract(epoch FROM clock_timestamp())",
        ScriptedReply::Rows(vec![FixtureRow::new().f64("now", 1000.0)]),
    );
    sessions.on_sql(
        "coding_tasks WHERE owner_id = $1 AND project_alias = $2 AND (correlation_id",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_workflow_reviews",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_workflow_actions",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT * FROM forge_agent.coding_reviews WHERE",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_publications",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_hosted_checks",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "FROM forge_agent.jenkins_stage_results",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "delivery_retry_projection",
        ScriptedReply::json_col(json!({"scope": "active"})),
    );
    sessions.on_sql("delivery_scope", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "SELECT id, correlation_id, project_alias, base_revision, mode, agent_profile",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", cid)
            .text("project_alias", "homelab")
            .text("base_revision", sha40('a'))
            .text("mode", "implement")
            .text("agent_profile", "codex")
            .text("recipe_digest", sha64('c'))
            .text("status", "awaiting_review")
            .i64("revision", 2)
            .timestamp("created_at", now)
            .text("task_kind", "feature")
            .opt_json("defect", None)
            .opt_text("title", None)
            .text("prompt", "Run CI\nDetails")
            .text("acceptance_criteria", "Green")
            .opt_uuid("latest_attempt_id", Some(attempt_id))
            .opt_uuid("plan_decision_id", Some(uid))
            .bool("review_required", false)
            .bool("workflow_required", true)
            .opt_uuid("workflow_id", Some(uid))
            .opt_uuid("workflow_review_id", None)
            .opt_uuid("repair_root_task_id", None)]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("attempt_id", attempt_id)
            .text("worker_id", "w1")
            .text("phase", "stopped")
            .timestamp("started_at", now)
            .opt_timestamp("finished_at", Some(now))
            .text("summary", "done")
            .opt_timestamp("published_at", Some(now))
            .opt_text("result_sha256", Some(&sha64('r')))
            .opt_i64("result_byte_count", Some(12))
            .opt_i32("result_chunk_count", Some(1))]),
    );
    sessions.on_sql(
        "SELECT receipt_id FROM forge_agent.coding_reconciliation_receipts",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().uuid("receipt_id", uid))),
    );
    sessions.on_sql("SELECT jsonb_strip_nulls", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "SELECT EXISTS(SELECT FROM forge_agent.coding_plan_decisions",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("exists", true))),
    );
    sessions.on_sql(
        "has_table_privilege",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("ok", true))),
    );
    let other_scope = Uuid::new_v4();
    sessions.on_sql(
        "SELECT * FROM forge_agent.agent_branch_state",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("project_alias", "homelab")
            .text("agent_profile", "codex")
            .text("branch_name", "feature/codex")
            .text("branch_scope", "codex")
            .opt_text("head_commit_sha", Some(&sha40('a')))
            .opt_text("fetched_main_sha", Some(&sha40('b')))
            .opt_timestamp("fetched_main_at", Some(now))
            .text("sync_status", "synced")
            .json("conflict_paths", json!([]))
            .text("cache_status", "warm")
            .opt_timestamp("cache_updated_at", Some(now))
            .opt_uuid("last_task_id", Some(uid))
            .opt_uuid("last_correlation_id", Some(cid))
            .text("reservation_status", "active")
            .opt_text("active_scope_kind", Some("workflow"))
            .opt_uuid("active_scope_id", Some(other_scope))
            .opt_uuid("active_root_task_id", Some(other_scope))
            .opt_uuid("active_task_id", Some(other_scope))
            .opt_text("active_pr_url", None)
            .i64("reservation_epoch", 2)
            .opt_text("reservation_blocker", None)]),
    );
    sessions.on_sql(
        "SELECT to_jsonb(q) AS value",
        ScriptedReply::Rows(vec![FixtureRow::new().json(
            "value",
            json!({
                "task_id": uid.to_string(),
                "created_at": "2026-12-05T12:00:00+00:00",
                "updated_at": "2026-12-05T12:00:01Z",
                "status": "completed",
            }),
        )]),
    );

    let st = store(&sessions);
    let view = st.get("homelab", uid).unwrap_or_else(|e| {
        panic!(
            "get failed ({e:?}), last sql: {:?}",
            sessions.sql_log().last()
        )
    });
    assert_eq!(view.summary.task_id, uid);
    assert_eq!(view.summary.title.as_deref(), Some("Run CI"));

    // list_tasks raw status + cursor + scopes
    sessions.on_sql(
        "SELECT created_at, id FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .timestamp("created_at", now)
            .uuid("id", uid)]),
    );
    sessions.on_sql(
        "WHERE t.owner_id = $1 AND t.project_alias = $2",
        ScriptedReply::Rows(vec![
            FixtureRow::new()
                .uuid("id", uid)
                .uuid("correlation_id", cid)
                .text("project_alias", "homelab")
                .text("base_revision", sha40('a'))
                .text("mode", "implement")
                .text("agent_profile", "codex")
                .text("recipe_digest", sha64('c'))
                .text("status", "awaiting_review")
                .i64("revision", 2)
                .timestamp("created_at", now)
                .opt_text("title", Some("T1"))
                .opt_uuid("workflow_id", Some(uid))
                .bool("workflow_required", true)
                .text("task_kind", "feature")
                .opt_json("defect", None)
                .opt_text("workflow_phase", Some("implement")),
            FixtureRow::new()
                .uuid("id", Uuid::new_v4())
                .uuid("correlation_id", cid)
                .text("project_alias", "homelab")
                .text("base_revision", sha40('a'))
                .text("mode", "implement")
                .text("agent_profile", "codex")
                .text("recipe_digest", sha64('c'))
                .text("status", "awaiting_review")
                .i64("revision", 2)
                .timestamp("created_at", now)
                .opt_text("title", Some("T2"))
                .opt_uuid("workflow_id", None)
                .bool("workflow_required", false)
                .text("task_kind", "feature")
                .opt_json("defect", None)
                .opt_text("workflow_phase", None),
        ]),
    );
    let page = st
        .list_tasks(
            "homelab",
            Some("awaiting_review"),
            1,
            Some(uid),
            true,
            Some("feature"),
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.next_cursor.is_some());

    // list_scope path for "active"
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
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", cid)
            .text("project_alias", "homelab")
            .text("base_revision", sha40('a'))
            .text("mode", "implement")
            .text("agent_profile", "codex")
            .text("recipe_digest", sha64('c'))
            .text("status", "queued")
            .i64("revision", 1)
            .timestamp("created_at", now)
            .opt_text("title", Some("Scoped"))
            .opt_uuid("workflow_id", Some(uid))
            .bool("workflow_required", true)
            .text("task_kind", "feature")
            .opt_json("defect", None)
            .opt_text("workflow_phase", Some("implement"))
            .opt_timestamp("list_updated_at", Some(now))
            .opt_bool("workflow_enabled", Some(true))
            .opt_json("delivery", None)]),
    );
    assert!(st
        .list_tasks("homelab", Some("active"), 10, None, false, None)
        .unwrap()
        .scope_counts
        .is_some());
    assert!(st
        .list_tasks("homelab", None, 99, None, false, None)
        .is_err());
    assert!(st
        .list_tasks("homelab", Some("bogus"), 10, None, false, None)
        .is_err());

    // events
    sessions.on_sql(
        "SELECT id, correlation_id, project_alias, revision, status, workflow_id FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", cid)
            .text("project_alias", "homelab")
            .i64("revision", 2)
            .text("status", "awaiting_review")
            .opt_uuid("workflow_id", Some(uid))]),
    );
    sessions.on_sql(
        "SELECT attempt_id FROM forge_agent.coding_attempts",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("attempt_id", attempt_id)]),
    );
    sessions.on_sql(
        "SELECT EXISTS(SELECT FROM forge_agent.coding_workflows",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("exists", true))),
    );
    sessions.on_sql(
        "SELECT EXISTS(SELECT FROM forge_agent.coding_tasks",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().bool("exists", true))),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_events",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("event_id", Uuid::new_v4())
            .uuid("correlation_id", cid)
            .i64("sequence", 1)
            .text("event_kind", "checkpoint")
            .timestamp("created_at", now)
            .json(
                "payload",
                json!({
                    "actor": {"kind": "operator", "id": "leo"},
                    "cause": "operator_request",
                    "related_task_id": uid.to_string(),
                }),
            )]),
    );
    let ev = st.events("homelab", uid, 0, 10).unwrap();
    assert_eq!(ev.items.len(), 1);
    assert!(st.events("homelab", uid, 0, 500).is_err());

    // result
    let body = "hello-é-world";
    let body_sha = sha64_bytes(body.as_bytes());
    sessions.on_sql(
        "SELECT result_sha256, result_byte_count, result_chunk_count, published_at FROM forge_agent.coding_attempts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .opt_timestamp("published_at", Some(now))
            .opt_text("result_sha256", Some(&body_sha))
            .opt_i64("result_byte_count", Some(body.len() as i64))]),
    );
    sessions.on_sql(
        "FROM forge_agent.coding_result_chunks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .i32("chunk_index", 0)
            .text("content", body)
            .i32("byte_length", body.len() as i32)
            .i64("start_byte", 0)
            .i64("end_byte", body.len() as i64)]),
    );
    let chunk = st.result("homelab", uid, attempt_id, None, 7).unwrap();
    assert_eq!(chunk.content, "hello-");
    assert!(chunk.next_cursor.is_some());
    let chunk2 = st
        .result("homelab", uid, attempt_id, chunk.next_cursor.as_deref(), 64)
        .unwrap();
    assert_eq!(chunk2.content, "é-world");
    assert!(chunk2.next_cursor.is_none());

    // cicd_stage_log: errors, tests, console
    sessions.on_sql(
        "SELECT id, correlation_id, workflow_id, repair_root_task_id FROM forge_agent.coding_tasks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", cid)
            .opt_uuid("workflow_id", Some(uid))
            .opt_uuid("repair_root_task_id", None)]),
    );
    sessions.on_sql(
        "OR id = $5 OR repair_root_task_id = $5",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("id", uid)
            .uuid("correlation_id", cid)]),
    );
    let console_bytes = b"console ok".to_vec();
    let console_sha = sha64_bytes(&console_bytes);
    sessions.on_sql(
        "SELECT forge_agent.delivery_projection",
        ScriptedReply::Rows(vec![FixtureRow::new().opt_json(
            "value",
            Some(json!({
                "verification": {"verification_id": uid.to_string(), "commit_sha": sha40('a')}
            })),
        )]),
    );
    sessions.on_sql(
        "to_regclass('forge_agent.jenkins_stage_results')",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("present", true)]),
    );
    sessions.on_sql(
        "SELECT stage_index, phase_id",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .i32("stage_index", 0)
            .text("phase_id", "test")
            .text("logical_stage_id", "unit")
            .text("label", "Unit")
            .text("status", "failed")
            .opt_i32("returncode", Some(1))
            .opt_i32("tests_passed", Some(3))
            .opt_i32("tests_failed", Some(1))
            .opt_i32("tests_skipped", Some(0))
            .opt_json(
                "test_summary",
                Some(json!({"cases": [{"name": "t1", "status": "fail"}]})),
            )
            .opt_text("error_excerpt", Some("panic here"))
            .opt_text("log_sha256", Some(&console_sha))
            .i32("log_byte_count", console_bytes.len() as i32)
            .i32("log_chunk_count", 1)]),
    );
    sessions.on_sql(
        "FROM forge_agent.jenkins_stage_log_chunks",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .i32("stage_index", 0)
            .i32("chunk_index", 0)
            .i32("byte_offset", 0)
            .i32("byte_len", console_bytes.len() as i32)
            .text("chunk_sha256", &console_sha)
            .bytes("chunk_bytes", console_bytes)]),
    );
    assert_eq!(
        st.cicd_stage_log("homelab", uid, cid, uid, "unit", "errors", None, true)
            .unwrap()
            .content,
        "panic here"
    );
    assert!(st
        .cicd_stage_log("homelab", uid, cid, uid, "unit", "tests", None, true)
        .unwrap()
        .content
        .contains("Tests: 3 passed, 1 failed"));
    let con = work_read_cicd::cicd_stage_log(
        &st,
        "homelab",
        uid,
        cid,
        uid,
        LogPage {
            stage_id: "unit",
            view: "console",
            cursor_token: None,
            limit_bytes: 4,
        },
        true,
    )
    .unwrap();
    assert_eq!(con.content, "cons");
    assert!(con.truncated);
    assert!(st
        .cicd_stage_log("homelab", uid, cid, uid, "unit", "bad_view", None, false)
        .is_err());
}

#[test]
fn work_catalog_policy_identity_and_workspace_store_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let now = Utc::now();
    let digest = forge_work::workflow::NATIVE_POLICY_DIGESTS[0];

    sessions.on_sql(
        "FROM forge_agent.coding_worker_readiness",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .timestamp("observed_at", now)
            .bool("is_fresh", true)
            .json("projects", json!([{"alias": "homelab", "base_revision": sha40('a')}]))
            .text("policy_digest", digest)
            .json("profiles", json!([
                {"alias": "codex-author", "backend": "codex", "model": "gpt-5", "modes": ["plan", "implement", "review"]}
            ]))]),
    );
    sessions.on_sql(
        "coding_workflows w",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("project_alias", "homelab")
            .opt_text("merge_commit", Some(&sha40('b')))]),
    );
    sessions.on_sql(
        "coding_identity_register",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("identity_id", uid)
            .i32("generation", 1)]),
    );
    sessions.on_sql(
        "to_regprocedure('forge_agent.coding_identity_register",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ready", true)]),
    );
    sessions.on_sql(
        "delivery_project_head",
        ScriptedReply::json_col(json!({"commit_sha": sha40('c')})),
    );
    sessions.on_sql(
        "delivery_retry_projection",
        ScriptedReply::json_col(json!({"active": false})),
    );
    sessions.on_sql(
        "to_regclass('forge_agent.agent_branch_state')",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("has_table", true)]),
    );
    sessions.on_sql(
        "FROM forge_agent.agent_branch_state",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("project_alias", "homelab")
            .text("agent_profile", "codex-author")
            .text("branch_name", "feature/codex")
            .text("branch_scope", "codex")
            .opt_text("head_commit_sha", Some(&sha40('a')))
            .opt_text("fetched_main_sha", Some(&sha40('b')))
            .opt_timestamp("fetched_main_at", Some(now))
            .text("sync_status", "synced")
            .json("conflict_paths", json!([]))
            .text("cache_status", "warm")
            .opt_timestamp("cache_updated_at", Some(now))
            .opt_uuid("last_task_id", Some(uid))
            .opt_uuid("last_correlation_id", Some(uid))
            .text("reservation_status", "idle")
            .opt_text("active_scope_kind", None)
            .opt_uuid("active_scope_id", None)
            .opt_uuid("active_root_task_id", None)
            .opt_uuid("active_task_id", None)
            .opt_text("active_pr_url", None)
            .i64("reservation_epoch", 1)
            .opt_text("reservation_blocker", None)]),
    );
    sessions.on_sql("external_readiness", ScriptedReply::json_col(json!([])));

    let config = parse_work_config(&json!({
        "owner": "fixture",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["review", "implement", "plan"],
        "profiles": {
            "codex-author": {
                "backend": "codex", "model": "gpt-5", "label": "Codex author",
                "resource_profile": "forge-coding-v10", "branch": "feature/codex", "execution_enabled": true
            },
            "grok-primary": {
                "backend": "grok", "model": "fixture", "resource_profile": "forge-coding-v10",
                "branch": "feature/grok", "execution_enabled": true
            }
        },
        "project_workflows": {
            "homelab": {"author_profile": "codex-author", "reviewer_profile": "grok-primary"}
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap();

    let tx = WorkflowTransactions::new(Arc::new(sessions.clone()));
    let catalog = PgWorkCatalog {
        dao: CatalogDao::new(Arc::new(sessions.clone())),
        transactions: WorkflowTransactions::new(Arc::new(sessions.clone())),
        owner: "fixture".into(),
        has_external_profiles: false,
        delivery_enabled: true,
        retry_events: true,
    };
    let res = catalog.catalog_options(&config, true).unwrap_or_else(|e| {
        panic!(
            "catalog_options failed ({e:?}), last sql: {:?}",
            sessions.sql_log().last()
        )
    });
    assert_eq!(res["worker_status"], "ready");
    assert!(!res["projects"].as_array().unwrap().is_empty());

    // Exercise has_external_profiles + owner mismatch error + branch fallback path
    let ext_catalog = PgWorkCatalog {
        dao: CatalogDao::new(Arc::new(sessions.clone())),
        transactions: WorkflowTransactions::new(Arc::new(sessions.clone())),
        owner: "fixture".into(),
        has_external_profiles: true,
        delivery_enabled: true,
        retry_events: true,
    };
    let ext_config = parse_work_config(&json!({
        "owner": "fixture",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["review", "implement", "plan"],
        "identity_protocol": "content-v2",
        "profiles": {
            "codex-author": {
                "backend": "codex", "model": "gpt-5", "label": "Codex author",
                "resource_profile": "forge-coding-v10", "branch": "feature/codex", "execution_enabled": true
            },
            "grok-primary": {
                "backend": "grok", "model": "fixture", "resource_profile": "forge-coding-v10",
                "branch": "feature/grok", "execution_enabled": true
            },
            "muse-db-primary": {
                "backend": "muse", "model": "external-runner", "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse", "execution_enabled": true
            }
        },
        "project_workflows": {
            "homelab": {"author_profile": "codex-author", "reviewer_profile": "grok-primary"}
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap();
    sessions.on_sql(
        "forge_external_agent_api.catalogue",
        ScriptedReply::json_col(json!([
            {
                "profile_alias": "muse-db-primary",
                "project_alias": "homelab",
                "runner_id": "muse-runner-1",
                "is_fresh": true,
                "observed_at": "2026-12-05T12:00:00Z"
            }
        ])),
    );
    sessions.on_sql(
        "FROM forge_agent.agent_branch_state",
        ScriptedReply::Rows(Vec::new()),
    );
    assert!(ext_catalog.catalog(&ext_config).is_ok());

    let wrong_cfg = parse_work_config(&json!({
        "owner": "other-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["review"],
        "profiles": {
            "codex-author": {"backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10"}
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap();
    assert!(ext_catalog.catalog(&wrong_cfg).is_err());

    let pi = PgPolicyIdentity {
        store: PgWorkStore::new(
            Arc::new(sessions.clone()),
            "fixture",
            vec!["homelab".into()],
            10,
            ReviewPolicy::agent_defaults(),
        )
        .with_recipe_catalog(&config)
        .unwrap(),
    };
    assert!(pi
        .policy_identity(
            "homelab",
            "workflow_policy",
            &json!({"policy_digest": sha64('d'), "a": 1})
        )
        .is_some());
    assert!(pi
        .policy_identity("homelab", "workflow_policy", &json!({"a": 1}))
        .is_none());

    // workspace_store::dispatch_with (restore & save)
    let tab = "a".repeat(32);
    let lease = "b".repeat(64);
    sessions.on_sql(
        "INSERT INTO forge_agent.ide_workspace_history",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "SELECT revision FROM forge_agent.ide_workspace_history",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().i64("revision", 1))),
    );
    sessions.on_sql("SELECT lease,revision", ScriptedReply::Rows(vec![]));
    sessions.on_sql(
        "DELETE FROM forge_agent.ide_workspace_tabs",
        ScriptedReply::Affected(0),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.ide_workspace_tabs",
        ScriptedReply::Affected(1),
    );
    let restored = dispatch_with(
        &tx,
        &json!({"operation": "restore", "tab": tab, "preserve_chat": true}),
    )
    .unwrap();
    assert!(restored["lease"].as_str().is_some());

    let snap_ok = json!({
        "chat": {"selected": 0, "conversations": []},
        "workbench": null,
        "workbench_open": false,
    });
    sessions.on_sql(
        "SELECT lease,revision",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("lease", &lease)
            .i64("revision", 1)
            .i64("base_history_revision", 1)
            .text("base_history_fingerprint", &sha64('0'))
            .opt_json("snapshot", Some(snap_ok.clone()))
            .bool("chat_history_enabled", false)]),
    );
    sessions.on_sql(
        "UPDATE forge_agent.ide_workspace_tabs",
        ScriptedReply::Affected(1),
    );
    let saved = dispatch_with(
        &tx,
        &json!({
            "operation": "save",
            "tab": tab,
            "preserve_chat": true,
            "lease": lease,
            "revision": 2,
            "snapshot": snap_ok,
        }),
    )
    .unwrap();
    assert_eq!(saved, json!({}));

    // Rich workbench + pending_run snapshot exercises workspace_snapshot bookmark & declarations
    let chat_id = Uuid::new_v4().to_string();
    let rich_snap = json!({
        "chat": {
            "selected": 0,
            "model_id": "gemini-3.pro",
            "conversations": [{
                "chat_id": chat_id,
                "revision": 1,
                "draft": "hello",
                "messages": []
            }],
            "pending_run": {
                "chat_id": chat_id,
                "idempotency_key": Uuid::new_v4().to_string(),
                "run_id": Uuid::new_v4().to_string(),
                "expected_revision": 1,
                "model_id": "gemini-3.pro"
            }
        },
        "workbench": {
            "node_key": "file.rs",
            "project": "homelab",
            "entry": {
                "kind": "file",
                "path": [
                    {"encoding": "utf8", "value": "src"},
                    {"encoding": "windows_wide", "value": [65, 66]}
                ],
                "declaration": [{
                    "kind": "impl",
                    "name": "MyImpl",
                    "module_inline": null,
                    "implementation": {
                        "target": "StructA",
                        "trait_path": "TraitB",
                        "negative": false,
                        "is_unsafe": false
                    }
                }]
            }
        },
        "workbench_open": true,
    });
    sessions.on_sql(
        "SELECT lease,revision",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("lease", &lease)
            .i64("revision", 1)
            .i64("base_history_revision", 1)
            .text("base_history_fingerprint", &sha64('0'))
            .opt_json("snapshot", Some(rich_snap.clone()))
            .bool("chat_history_enabled", false)]),
    );
    dispatch_with(
        &tx,
        &json!({
            "operation": "save",
            "tab": tab,
            "preserve_chat": true,
            "lease": lease,
            "revision": 2,
            "snapshot": rich_snap,
        }),
    )
    .unwrap();
    assert!(dispatch_with(&tx, &json!({"operation": "save", "tab": tab, "preserve_chat": true, "lease": "c".repeat(64), "revision": 2, "snapshot": snap_ok})).is_err());
    assert!(dispatch_with(
        &tx,
        &json!({"operation": "bad", "tab": tab, "preserve_chat": true})
    )
    .is_err());

    // external_workflow module (enqueue_work_admission, project_workflow, project_work_task)
    use crate::io_client::{TransactionClient, TransactionMode};
    use crate::manager::strategies::work::external_workflow::{
        enqueue_work_admission, project_work_task, project_workflow,
    };
    let no_cat_store = store(&sessions);
    let _ = sessions.execute(TransactionMode::Default, &mut |tx| {
        assert!(
            enqueue_work_admission(tx, &no_cat_store, "homelab", uid, "muse-db-primary").is_err()
        );
        assert!(project_workflow(tx, &no_cat_store, "homelab", uid)
            .unwrap()
            .is_none());
        assert_eq!(
            project_work_task(tx, &no_cat_store, "homelab", uid, "muse-db-primary").unwrap(),
            (None, None)
        );
        Ok(())
    });

    let mut ext_cfg_val = json!({
        "owner": "codex",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["review", "implement", "plan"],
        "identity_protocol": "content-v2",
        "profiles": {
            "codex-primary": {"backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10"},
            "muse-db-primary": {"backend": "muse", "model": "external-runner", "resource_profile": "forge-external-db-v2", "branch": "feature/muse", "execution_enabled": true}
        },
        "external_workflows": {"homelab": {"author_profile": "muse-db-primary", "reviewer_profile": "codex-primary"}},
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    });
    let ext_cfg_full = parse_work_config(&ext_cfg_val).unwrap();
    let _ = &mut ext_cfg_val;
    let ext_store = store(&sessions).with_recipe_catalog(&ext_cfg_full).unwrap();
    sessions.set_fallback(ScriptedReply::Rows(Vec::new()));
    sessions.on_sql(
        "SELECT forge_external_agent_api.enqueue",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().uuid("id", uid))),
    );
    sessions.on_sql(
        "SELECT forge_external_agent_api.project",
        ScriptedReply::json_col(serde_json::Value::Null),
    );
    sessions.on_sql(
        "SELECT forge_external_agent_api.artifact_by_task",
        ScriptedReply::json_col(serde_json::Value::Null),
    );
    let _ = sessions.execute(TransactionMode::Default, &mut |tx| {
        assert!(enqueue_work_admission(tx, &ext_store, "homelab", uid, "codex-primary").is_err());
        let _ = enqueue_work_admission(tx, &ext_store, "homelab", uid, "muse-db-primary");
        let _ = project_work_task(tx, &ext_store, "homelab", uid, "muse-db-primary");
        Ok(())
    });
}
