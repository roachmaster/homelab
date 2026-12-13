//! Disposable PG16 coverage for production enrollment and the Stage-1 data path.
#![cfg(feature = "test-support")]

use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{
    PgConfig, PgStage1EvidenceStore, PgWorkQueueStore, PgWorkStore, ReviewPolicy,
};
use forge_work::branch_guardian::feature_merge::RemotePullRequest;
use forge_work::branch_guardian::Revision;
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use forge_work::kernel::{
    frozen_feature_merge_policy_json, ArtifactBlob, Stage1EvidenceAppendInput, Stage1EvidenceRule,
    VisibilityBoundary,
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::{native_policy_matches, parse_work_config};
use forge_work::work_queue::{
    empty_metadata, AdvanceStageInput, BacklogEnqueueInput, ClaimWorkspaceOrderBindingInput,
    WorkItemKind, WorkQueueService, WorkState,
};
use forge_work::work_requests::SubmitRequest;
use forge_work::WorkAdmissionPort;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[test]
fn enrolled_policy_follows_coding_admission_through_stage1_decision() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let project = "homelab";
    cluster.enroll_kernel_principals(owner, project).unwrap();
    cluster.enroll_kernel_principals(owner, project).unwrap();
    let pg = |user: &str| PgConfig {
        host: cluster.root.display().to_string(),
        user: user.into(),
        ..PgConfig::new(owner)
    };
    let config = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": [project],
        "allowed_modes": ["plan", "implement", "review"],
        "profiles": {
            "codex-primary": {
                "backend": "codex", "model": "gpt-5",
                "resource_profile": "forge-coding-v10", "branch": "feature/codex"
            },
            "agy-primary": {
                "backend": "antigravity", "model": "fixture",
                "resource_profile": "forge-coding-v10", "branch": "feature/agy"
            }
        },
        "project_workflows": { "homelab": { "author_profile": "codex-primary", "reviewer_profile": "agy-primary" } },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap();
    let snapshot = config
        .project_workflow(project)
        .unwrap()
        .snapshot(&config, &config.repair_policy, &native_policy_matches)
        .unwrap();
    let root_policy = snapshot["policy_digest"].as_str().unwrap().to_string();
    let admission = PgWorkStore::new(
        Arc::new(DatabaseSessionFactory::new(pg("forge_agent"))),
        owner,
        vec![project.into()],
        config.max_pending,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&config)
    .unwrap()
    .with_kernel_dual_write(true);
    let base = "1".repeat(40);
    let admitted = admission
        .submit(&SubmitRequest {
            workflow_policy_id: None,
            delivery_admission: None,
            project_alias: project.into(),
            base_revision: base,
            mode: "implement".into(),
            agent_profile: "codex-primary".into(),
            recipe_digest: config
                .resolve_recipe("codex-primary", "implement")
                .unwrap()
                .digest,
            prompt: "Implement the admitted Stage-1 task".into(),
            acceptance_criteria: "Both evidence rules pass".into(),
            idempotency_key: "admit-stage-scoped-policy".into(),
            auto_repair: false,
            workflow_policy_digest: Some(root_policy.clone()),
            workflow_snapshot: Some(snapshot),
            actor: Actor::new(ActorKind::Operator, "operator"),
            task_kind: "feature".into(),
            defect: None,
        })
        .unwrap();
    let correlation = admitted.task.task_id;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (version, sequence, stage_digest) = rt.block_on(async {
        let reader = cluster.connect("postgres").await.unwrap();
        let row = reader
            .query_one(
                "SELECT o.version, o.last_seq, o.policy_digest, fp.policy_kind, b.policy_digest
               FROM forge_kernel.orchestrations o
               JOIN forge_kernel.frozen_policies fp ON fp.policy_digest = o.policy_digest
               JOIN forge_kernel.orchestration_stage_policy_bindings b
                 ON b.correlation_id = o.correlation_id
                AND b.policy_scope = 'stage1_feature_merge'
              WHERE o.correlation_id = $1",
                &[&correlation],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(2), root_policy);
        assert_eq!(row.get::<_, String>(3), "workflow_snapshot");
        (
            row.get::<_, i64>(0),
            row.get::<_, i64>(1),
            row.get::<_, String>(4),
        )
    });
    assert_ne!(root_policy, stage_digest);

    let queue = WorkQueueService::new(
        owner,
        [project.to_string()].into_iter().collect(),
        PgWorkQueueStore::new(pg("forge_agent"), VisibilityBoundary::Internal),
    )
    .unwrap();
    let enqueued = queue
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: project.into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: Some(correlation),
            parent_work_item_id: None,
            work_key: Some("Q13C-STAGE-PIN".into()),
            work_kind: WorkItemKind::Feature,
            title: "Admitted Stage-1 task".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec![],
            explicit_dependencies: vec![],
            policy_digest: Some(root_policy),
            idempotency_key: Some("enqueue-stage-scoped-policy".into()),
            metadata: empty_metadata(),
            now_unix_ms: 0,
        })
        .unwrap();
    // Exercise the existing claim API with fixture Kubernetes identities. The coding
    // worker and workspace supervisor do not yet pass these identities between them.
    let lease = Uuid::new_v4();
    let job = Uuid::new_v4();
    let token = Uuid::new_v4();
    let claim = queue
        .claim_next_with_workspace_binding(
            project,
            "forge_coding_worker",
            token,
            None,
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: lease,
                writer_job_uid: job,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(claim.item.work_item_id, enqueued.item.work_item_id);
    let tree = "2".repeat(40);
    let head = "3".repeat(40);
    let advanced = queue
        .advance_stage(AdvanceStageInput {
            work_item_id: claim.item.work_item_id,
            expected_version: claim.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree.clone()),
            candidate_commit_oid: Some(head.clone()),
            now_unix_ms: 0,
        })
        .unwrap();
    let binding = queue
        .find_claim_binding_by_workspace_order(lease)
        .unwrap()
        .unwrap();
    assert_eq!(binding.claim_id, token);
    assert_eq!(binding.writer_job_uid, job);
    assert_eq!(binding.work_item_id, advanced.work_item_id);
    assert!(advanced.lease_token.is_none());

    let guard = PgStage1EvidenceStore::new(pg("forge_coding_reconciler"), project);
    let policy = guard
        .load_frozen_feature_merge_policy(&stage_digest)
        .unwrap()
        .unwrap();
    assert_eq!(
        frozen_feature_merge_policy_json(&policy).unwrap().0,
        stage_digest
    );
    let verifier = PgStage1EvidenceStore::new(pg("forge_ci_verifier"), project);
    let mut references = Vec::new();
    for (offset, evidence_rule, rule) in [
        (0, Stage1EvidenceRule::UnitTestRun, &policy.unit_test_run),
        (
            1,
            Stage1EvidenceRule::ComponentTestReport,
            &policy.component_test_report,
        ),
    ] {
        let body = serde_json::to_vec(&json!({
            "schema_version": 1, "policy_version": policy.version, "suite": rule.suite,
            "execution_profile": rule.execution_profile, "result": "passed", "candidate_tree_sha": tree,
        })).unwrap();
        let artifact = ArtifactBlob::from_bytes("application/json", body).unwrap();
        let reference = StageOneArtifactRef {
            locator: format!("artifact/{}", evidence_rule.as_str()),
            sha256: artifact.sha256.clone(),
        };
        let receipt = verifier
            .append_evidence(&Stage1EvidenceAppendInput {
                correlation_id: correlation,
                expected_version: version + offset,
                expected_last_seq: sequence + offset,
                sub_event_id: Uuid::new_v4(),
                node_name: "stage1.report".into(),
                claimed_actor_id: None,
                idempotency_key: format!("record-{}", evidence_rule.as_str()),
                causation_ids: vec![],
                stage: "stage1_verify".into(),
                locator: reference.locator.clone(),
                evidence_rule,
                suite: rule.suite.clone(),
                execution_profile: rule.execution_profile.clone(),
                policy_version: policy.version.clone(),
                candidate_tree_sha: tree.clone(),
                artifact,
                now_unix_ms: chrono::Utc::now().timestamp_millis(),
            })
            .unwrap();
        assert_eq!(receipt.authenticated_db_role, "forge_ci_verifier");
        assert_eq!(receipt.policy_digest, stage_digest);
        references.push(reference);
    }
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: owner.into(),
            project: project.into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease,
            branch: "feature/codex".into(),
            head_sha: head.clone(),
        },
        work_item_id: advanced.work_item_id,
        pr_number: 101,
        candidate_tree_sha: tree.clone(),
        unit_test_run: references[0].clone(),
        component_test_report: references[1].clone(),
    };
    let remote = RemotePullRequest {
        number: 101,
        head_branch: "feature/codex".into(),
        base_branch: "main".into(),
        head: Revision { oid: head, tree },
    };
    let unit = guard
        .resolve_for_orchestration(correlation, &ready.candidate_tree_sha, &ready.unit_test_run)
        .unwrap();
    let component = guard
        .resolve_for_orchestration(
            correlation,
            &ready.candidate_tree_sha,
            &ready.component_test_report,
        )
        .unwrap();
    assert_eq!(
        policy
            .check(&ready, &remote, unit.as_ref(), component.as_ref())
            .unwrap()
            .pr_number(),
        101
    );
}
