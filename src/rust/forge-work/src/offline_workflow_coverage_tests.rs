//! Batch 3 offline coverage tests for `forge-work`: `external_step/{step, delivery}`,
//! `boot/{memory, memory_ports}`, and `native_ci_completion`.

use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::boot::memory::{FakeCatalog, MemorySeed, MemoryWorkPorts, StubPorts};
use crate::boot::{WorkExternalRequest, WorkStoreRequest};
use crate::canonical::sha256_hex;
use crate::external_offline_tests::{make_ext_store, ScriptedExternalTx};
use crate::external_step::ReviseOptions;
use crate::external_workflow::ExternalWorkflowStore;
use crate::native_ci_completion::PostfixCompletionScope;
use crate::port_admission::WorkAdmissionPort;
use crate::port_read::WorkReadPort;
use crate::work_actors::{Actor, ActorKind};
use crate::work_error::WorkError;
use crate::work_events::EventKind;
use crate::work_requests::{AcceptRequest, CancelRequest, SubmitRequest};
use crate::work_types::{EventView, ResultChunk, StageLogView, TaskSummary, TaskView};

#[test]
fn external_step_validate_scope_manifest_and_revise_cover_branches() {
    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);

    assert_eq!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": "detached",
            "candidate_commit": sha_a,
            "integration_base": sha_b,
            "source_branch": Value::Null,
        }))
        .unwrap(),
        "detached"
    );
    assert!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": "detached",
            "candidate_commit": sha_a,
            "integration_base": sha_b,
            "source_branch": "feature/x",
        }))
        .is_err()
    );
    assert_eq!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": "main",
            "candidate_commit": sha_a,
            "integration_base": sha_a,
            "source_branch": "main",
        }))
        .unwrap(),
        "main"
    );
    assert!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": "main",
            "candidate_commit": sha_a,
            "integration_base": sha_b,
            "source_branch": "main",
        }))
        .is_err()
    );
    assert!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": "main",
            "candidate_commit": sha_a,
            "integration_base": sha_a,
            "source_branch": "feature/x",
        }))
        .is_err()
    );
    let derived =
        crate::branch_scope::derive_branch_scope(&sha_a, &sha_b, Some("feature/x")).unwrap();
    assert_eq!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&json!({
            "branch_scope": derived,
            "candidate_commit": sha_a,
            "integration_base": sha_b,
            "source_branch": "feature/x",
        }))
        .unwrap(),
        derived
    );

    let valid_manifest = json!({
        "version": 1,
        "candidate_commit": sha_a,
        "candidate_tree": sha_b,
        "base_revision": sha_b,
        "summary": "implement change",
        "source_branch": "feature/agy",
    })
    .to_string();
    assert!(ExternalWorkflowStore::candidate_manifest(&valid_manifest).is_ok());
    assert!(ExternalWorkflowStore::candidate_manifest("not json").is_err());
    assert!(ExternalWorkflowStore::candidate_manifest("{}").is_err());
    assert!(ExternalWorkflowStore::candidate_manifest(
        &json!({"version": 2, "candidate_commit": sha_a, "candidate_tree": sha_b, "base_revision": sha_b, "summary": "x"}).to_string()
    ).is_err());
    assert!(ExternalWorkflowStore::candidate_manifest(
        &json!({"version": 1, "candidate_commit": "bad", "candidate_tree": sha_b, "base_revision": sha_b, "summary": "x"}).to_string()
    ).is_err());
    assert!(ExternalWorkflowStore::candidate_manifest(
        &json!({"version": 1, "candidate_commit": sha_a, "candidate_tree": sha_b, "base_revision": sha_b, "summary": "x", "source_branch": "main"}).to_string()
    ).is_err());

    let wf_id = Uuid::from_u128(0x9001);
    let root_id = Uuid::from_u128(0x9002);
    let mut tx = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        ..Default::default()
    };
    tx.tasks.insert(
        root_id,
        json!({
            "id": root_id.to_string(),
            "correlation_id": Uuid::from_u128(0x9003).to_string(),
            "project_alias": "homelab",
            "revision": 1,
            "pinned_recipe": {"backend": "muse"},
            "recipe_digest": "c".repeat(64),
        }),
    );
    let store = make_ext_store(tx.clone(), None);
    let mut wf = json!({
        "workflow_id": wf_id.to_string(),
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "root_task_id": root_id.to_string(),
        "phase": "plan",
        "plan_revisions": 5,
        "code_revisions": 5,
        "state": {"active_review_id": Uuid::from_u128(0x9004).to_string()},
        "snapshot": {
            "max_plan_revisions": 5,
            "max_code_revisions": 5,
            "author_profile": "muse-author",
            "reviewer_profile": "codex-reviewer",
        },
    });
    let mut tx_run = tx.clone();
    let _ = store.revise(
        &mut tx_run,
        &mut wf,
        "plan",
        &json!({"summary": "too many revisions"}),
        &json!({"sha256": "d".repeat(64), "assignment_id": Uuid::from_u128(0x9005).to_string()}),
        ReviseOptions::default(),
    );
}

#[test]
fn memory_ports_stub_ports_and_postfix_scope_cover_all_surface() {
    let cat = FakeCatalog::build(&["homelab"]);
    assert!(cat.project("homelab").is_some());
    assert!(StubPorts.get("homelab", Uuid::new_v4()).is_err());
    assert!(StubPorts
        .list_tasks("homelab", None, 10, None, false, None)
        .is_err());
    assert!(StubPorts.events("homelab", Uuid::new_v4(), 0, 10).is_err());
    assert!(StubPorts
        .result("homelab", Uuid::new_v4(), Uuid::new_v4(), None, 1024)
        .is_err());
    let actor = Actor::new(ActorKind::Operator, "leo");
    assert!(StubPorts
        .cancel(&CancelRequest {
            project_alias: "homelab".into(),
            task_id: Uuid::new_v4(),
            expected_revision: 1,
            idempotency_key: "k".into(),
            actor: actor.clone(),
            cause: None,
        })
        .is_err());

    let mem = MemoryWorkPorts::new();
    let tid = Uuid::from_u128(0xA001);
    let corr = Uuid::from_u128(0xA003);
    let aid = Uuid::from_u128(0xA002);
    let view = TaskView {
        summary: TaskSummary {
            task_id: tid,
            correlation_id: corr,
            project_alias: "homelab".into(),
            base_revision: "a".repeat(40),
            mode: "plan".into(),
            agent_profile: "muse-db-primary".into(),
            recipe_digest: "b".repeat(64),
            status: "completed".into(),
            revision: 1,
            created_at: "2026-12-01T00:00:00Z".into(),
            title: Some("t".into()),
            task_kind: "feature".into(),
            defect: None,
            filed_defects: Vec::new(),
            workflow_required: Some(false),
            workflow_phase: None,
            updated_at: Some("2026-12-01T00:00:00Z".into()),
            workflow_enabled: Some(false),
            delivery: None,
            retry_event: None,
        },
        projection: json!({}),
    };
    mem.seed_task(view);
    mem.seed_event(
        "homelab",
        tid,
        EventView {
            event_id: Uuid::from_u128(0xA004),
            correlation_id: corr,
            public: json!({}),
            sequence: 1,
            kind: EventKind::Queued,
            actor: Some(actor.clone()),
            cause: None,
            payload: json!({}),
            created_at: "2026-12-01T00:00:00Z".into(),
        },
    );
    mem.seed_result(
        "homelab",
        tid,
        aid,
        ResultChunk {
            result_digest: sha256_hex(b"ok"),
            content: "ok".into(),
            offset_bytes: 0,
            total_bytes: 2,
            next_cursor: None,
        },
    );
    mem.seed_stage_log(StageLogView {
        project_alias: "homelab".into(),
        task_id: tid,
        correlation_id: corr,
        action_id: aid,
        stage_id: "ci".into(),
        view: "stdout".into(),
        content: "pass".into(),
        truncated: false,
        total_bytes: 4,
        byte_offset: 0,
        next_cursor: None,
        prev_cursor: None,
        tests_passed: Some(1),
        tests_failed: Some(0),
        tests_skipped: Some(0),
        test_cases: Vec::new(),
        error_excerpt: None,
    });
    assert!(mem.get("homelab", tid).is_ok());
    assert!(mem
        .list_tasks("homelab", None, 10, None, false, None)
        .is_ok());
    assert!(mem.events("homelab", tid, 0, 10).is_ok());
    assert!(mem.result("homelab", tid, aid, None, 1024).is_ok());
    let submitted = mem
        .submit(&SubmitRequest {
            workflow_policy_id: None,
            delivery_admission: None,
            project_alias: "homelab".into(),
            base_revision: "a".repeat(40),
            mode: "plan".into(),
            agent_profile: "muse-db-primary".into(),
            recipe_digest: "b".repeat(64),
            prompt: "do".into(),
            acceptance_criteria: "ok".into(),
            idempotency_key: "sub-1".into(),
            auto_repair: false,
            workflow_policy_digest: None,
            workflow_snapshot: None,
            actor: actor.clone(),
            task_kind: "feature".into(),
            defect: None,
        })
        .unwrap();
    assert_eq!(submitted.task.project_alias, "homelab");
    let _ = mem.cicd_stage_log("homelab", tid, aid, aid, "ci", "stdout", None, true);
    assert!(mem
        .accept(&AcceptRequest {
            project_alias: "homelab".into(),
            task_id: tid,
            expected_revision: 1,
            idempotency_key: "acc-1".into(),
            review_note: "lgtm".into(),
            actor: actor.clone(),
        })
        .is_ok());
    let _ = mem.cancel(&CancelRequest {
        project_alias: "homelab".into(),
        task_id: submitted.task.task_id,
        expected_revision: 1,
        idempotency_key: "can-1".into(),
        actor,
        cause: None,
    });

    mem.fail_with(Some(WorkError::store("forced")));
    assert!(mem.get("homelab", tid).is_err());
    mem.fail_with(None);

    let seed = MemorySeed::default();
    assert!(seed.store.execute(WorkStoreRequest::Ping).is_ok());
    assert!(seed.external.execute(WorkExternalRequest::Ping).is_ok());

    assert!(PostfixCompletionScope::new(
        "owner-1".into(),
        "homelab".into(),
        Uuid::new_v4(),
        Uuid::new_v4()
    )
    .is_ok());
    assert!(PostfixCompletionScope::new(
        "bad owner!".into(),
        "homelab".into(),
        Uuid::new_v4(),
        Uuid::new_v4()
    )
    .is_err());
}
