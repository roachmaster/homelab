//! Disposable PG16 coverage for production enrollment and the Stage-1 data path.
#![cfg(feature = "test-support")]

use forge_core::{io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::boot::{
    installed_workspace_proxy, installed_workspace_publish_handoff, register_workspace_store,
    DatabaseSessionFactory, PgWriterGrants,
};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{
    AdvertisedProfile, AdvertisedProject, PgConfig, PgGuardianStore, PgSession,
    PgStage1EvidenceStore, PgWorkQueueStore, PgWorkStore, ReviewPolicy, WorkerApi,
};
use forge_work::branch_guardian::feature_merge::RemotePullRequest;
use forge_work::branch_guardian::feature_merge::{EvidenceResolver, MergeAdmission, MergedMain};
use forge_work::branch_guardian::Revision;
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use forge_work::kernel::{
    frozen_feature_merge_policy_json, ArtifactBlob, Stage1EvidenceAppendInput, Stage1EvidenceRule,
    VisibilityBoundary,
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::{native_policy_matches, parse_work_config};
use forge_work::work_queue::{
    empty_metadata, BacklogEnqueueInput, ClaimWorkspaceOrderBindingInput, TerminalOutcome,
    WorkItemKind, WorkQueueError, WorkQueueService,
};
use forge_work::work_requests::SubmitRequest;
use forge_work::worker::workspace_sync::{
    Assignment, BundleVerificationCompletion, GrantClusterRequest, GrantClusterResult,
    GrantStoreRequest, GrantStoreResult, SyncScope, Target, WorkspaceGrantTask,
};
use forge_work::WorkAdmissionPort;
use serde_json::json;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc,
};
use uuid::Uuid;

struct RunningWriter {
    lease: Uuid,
    job: Uuid,
    pod: Uuid,
}

impl IoClient for RunningWriter {
    type Request = GrantClusterRequest;
    type Response = GrantClusterResult;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, String> {
        match request {
            GrantClusterRequest::EnsureJob { intent, .. } if intent.lease == self.lease => {
                Ok(GrantClusterResult::Job(self.job))
            }
            GrantClusterRequest::ObservePods { intent, job }
                if (intent.lease, job) == (self.lease, self.job) =>
            {
                Ok(GrantClusterResult::Pods(vec![(
                    self.pod,
                    json!({"status": {"phase": "Running"}}),
                )]))
            }
            GrantClusterRequest::Deliver {
                intent, job, pod, ..
            } if (intent.lease, job, pod) == (self.lease, self.job, self.pod) => {
                Ok(GrantClusterResult::Delivered)
            }
            _ => Err("unexpected cluster request".into()),
        }
    }
}

#[test]
fn enrolled_policy_follows_coding_admission_through_stage1_decision() {
    run_workspace_claim_saga(ClaimPath::Queue);
}

#[test]
fn production_worker_claim_reserves_and_writer_grant_completes() {
    run_workspace_claim_saga(ClaimPath::Production);
}

#[test]
fn active_coding_assignment_without_reservation_denies_writer_grant() {
    run_workspace_claim_saga(ClaimPath::BeforeOrder);
}

#[test]
fn ambiguous_active_orders_roll_back_production_worker_claim() {
    run_workspace_claim_saga(ClaimPath::Ambiguous);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaimPath {
    Queue,
    Production,
    BeforeOrder,
    Ambiguous,
}

fn grant_coding_worker(cluster: &DisposablePostgresCluster, owner: &str, project: &str) {
    use forge_postgres::proxy::{Proxy, ProxyCommand, ProxyConfig};

    let token = Uuid::new_v4().simple().to_string();
    let path = cluster.root.join("workspace-claim-proxy-token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap()
        .write_all(token.as_bytes())
        .unwrap();
    let config = ProxyConfig::parse(&json!({
        "db": {"host": cluster.root, "port": 5432, "dbname": "forge_agent"},
        "listen": {"host": "127.0.0.1", "port": 0},
        "callers": {"coordinator": {"owner": owner, "token_file": path}}
    }))
    .unwrap();
    Proxy::connect(config)
        .unwrap()
        .execute(ProxyCommand {
            bearer: token,
            operation: "op.coding_worker_grant_insert".into(),
            args: json!({
                "worker_role": "forge_coding_worker",
                "owner_id": owner,
                "project_alias": project,
                "agent_profile": "codex-primary",
                "mode": "implement"
            }),
        })
        .unwrap();
}

fn run_workspace_claim_saga(path: ClaimPath) {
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

    let mut worker = if path == ClaimPath::Queue {
        None
    } else {
        grant_coding_worker(&cluster, owner, project);
        let mut worker = WorkerApi::new(
            PgSession::connect(pg("forge_coding_worker"))
                .unwrap()
                .with_kernel_dual_write(true),
        );
        let incarnation = Uuid::new_v4();
        worker
            .advertise(
                "workspace-claim-worker",
                incarnation,
                &[AdvertisedProject {
                    alias: project.into(),
                    base_revision: Some("1".repeat(40)),
                }],
                &[AdvertisedProfile {
                    alias: "codex-primary".into(),
                    backend: "codex".into(),
                    model: "gpt-5".into(),
                    modes: vec!["implement".into()],
                }],
                &forge_work::worker::policy::policy_digest(forge_work::worker::policy::POLICY_ID)
                    .unwrap(),
            )
            .unwrap();
        Some((worker, incarnation))
    };
    let mut claim = || {
        let (worker, incarnation) = worker.as_mut().unwrap();
        worker.claim(
            "workspace-claim-worker",
            *incarnation,
            &["codex-primary".into()],
        )
    };
    let counts = || {
        rt.block_on(async {
        cluster.connect("postgres").await.unwrap().query_one(
            "SELECT (SELECT count(*) FROM forge_agent.coding_attempts WHERE task_id=$1),
                    (SELECT count(*) FROM forge_kernel.sub_events WHERE correlation_id=$1),
                    (SELECT version FROM forge_kernel.orchestrations WHERE correlation_id=$1),
                    (SELECT count(*) FROM forge_kernel.work_claim_workspace_bindings),
                    (SELECT count(*) FROM forge_agent.workspace_job_orders WHERE job_uid IS NOT NULL)",
            &[&correlation],
        ).await.map(|row| (row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, i64>(2),
                            row.get::<_, i64>(3), row.get::<_, i64>(4))).unwrap()
    })
    };
    if path == ClaimPath::BeforeOrder {
        let plain = claim().unwrap().unwrap();
        assert_eq!(plain.task_id, correlation.to_string());
        assert_eq!(counts().3, 0);
    }

    let agent_pg = pg("forge_agent");
    let assignment = Assignment {
        scope: SyncScope {
            owner: owner.into(),
            project: project.into(),
            agent: "codex".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-codex-proxy-smoke-workspace".into(),
        branch: "feature/codex".into(),
    };
    let holder = Uuid::new_v4();
    let workspace = forge_core::bootstrap::Registry::new()
        .register(register_workspace_store(agent_pg.clone(), assignment.clone(), holder).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    let main = "1".repeat(40);
    workspace
        .desire(Target {
            sequence: 1,
            revision: main.clone(),
        })
        .unwrap();
    installed_workspace_proxy(agent_pg.clone(), assignment.clone(), holder)
        .unwrap()
        .run(())
        .unwrap();
    let lease = workspace.active_sync().unwrap().unwrap().lease;

    if path == ClaimPath::BeforeOrder {
        let before = counts();
        let grants = PgWriterGrants::new(DatabaseSessionFactory::new(pg(
            "forge_workspace_supervisor",
        )));
        let error = grants
            .execute(GrantStoreRequest::Bind {
                lease,
                job: Uuid::new_v4(),
                pod: Uuid::new_v4(),
            })
            .err()
            .expect("an unreserved active claim must refuse the grant");
        assert!(
            error.contains("active coding claim requires a reservation"),
            "{error}"
        );
        assert_eq!(counts(), before);
        return;
    }

    if path == ClaimPath::Ambiguous {
        let other = Assignment {
            scope: SyncScope {
                agent: "agy".into(),
                ..assignment.scope.clone()
            },
            claim: "forge-agy-proxy-smoke-workspace".into(),
            branch: "feature/agy".into(),
            ..assignment.clone()
        };
        let other_holder = Uuid::new_v4();
        let other_workspace = forge_core::bootstrap::Registry::new()
            .register(
                register_workspace_store(agent_pg.clone(), other.clone(), other_holder).unwrap(),
            )
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories()
            .1
            .create()
            .unwrap();
        other_workspace
            .desire(Target {
                sequence: 1,
                revision: main.clone(),
            })
            .unwrap();
        installed_workspace_proxy(agent_pg.clone(), other, other_holder)
            .unwrap()
            .run(())
            .unwrap();
        assert!(other_workspace.active_sync().unwrap().is_some());
        let before = counts();
        let error = claim().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("multiple active workspace orders"),
            "{error}"
        );
        assert_eq!(counts(), before);
        return;
    }

    let now = chrono::Utc::now().timestamp_millis();
    let clock = Arc::new(AtomicI64::new(now - 10_000));
    let queue = WorkQueueService::with_clock(
        owner,
        [project.to_string()].into_iter().collect(),
        PgWorkQueueStore::new(agent_pg.clone(), VisibilityBoundary::Internal),
        Arc::new({
            let clock = clock.clone();
            move || clock.load(Ordering::Relaxed)
        }),
    )
    .unwrap();
    let enqueue = |title: &str| {
        queue
            .enqueue_backlog(BacklogEnqueueInput {
                work_item_id: None,
                project_alias: project.into(),
                visibility_boundary: VisibilityBoundary::Internal,
                correlation_id: Some(correlation),
                parent_work_item_id: None,
                work_key: None,
                work_kind: WorkItemKind::Feature,
                title: title.into(),
                base_rank: 10,
                required_capability: "coding.task.execute".into(),
                touched_files: vec![],
                explicit_dependencies: vec![],
                policy_digest: Some(root_policy.clone()),
                idempotency_key: None,
                metadata: empty_metadata(),
                now_unix_ms: 0,
            })
            .unwrap()
            .item
    };
    let token = if path == ClaimPath::Production {
        let item = enqueue("Production worker claim");
        let claim = claim().unwrap().unwrap();
        assert_eq!(claim.task_id, correlation.to_string());
        rt.block_on(async {
            let reader = cluster.connect("postgres").await.unwrap();
            let row = reader
                .query_one(
                    "SELECT work_item_id, workspace_order_lease, writer_job_uid
                   FROM forge_kernel.work_claim_workspace_bindings WHERE claim_id=$1",
                    &[&claim.attempt_token],
                )
                .await
                .unwrap();
            assert_eq!(row.get::<_, Uuid>(0), item.work_item_id);
            assert_eq!(row.get::<_, Uuid>(1), lease);
            assert_eq!(row.get::<_, Option<Uuid>>(2), None);
        });
        claim.attempt_token
    } else {
        let previous = enqueue("Cancelled Stage-1 attempt");
        let current = enqueue("Admitted Stage-1 task");
        let reserve = |token, ttl| {
            queue.claim_next_with_workspace_binding(
                project,
                "forge_coding_worker",
                token,
                Some(ttl),
                ClaimWorkspaceOrderBindingInput::reserve(correlation, lease),
            )
        };
        assert!(matches!(
            reserve(Uuid::new_v4(), 5),
            Err(WorkQueueError::ClaimSelection { matches: 2, .. })
        ));
        queue
            .settle_terminal(
                previous.work_item_id,
                previous.version,
                TerminalOutcome::Cancelled,
            )
            .unwrap();

        let old_token = Uuid::new_v4();
        let old = reserve(old_token, 5).unwrap().unwrap();
        assert_eq!(old.item.work_item_id, current.work_item_id);
        assert_eq!(old.workspace_binding.unwrap().writer_job_uid, None);
        assert!(queue
            .find_claim_binding_by_workspace_order(lease)
            .unwrap()
            .is_none());

        assert!(matches!(
            queue.advance_workspace_claim(lease, "3".repeat(40), "2".repeat(40)),
            Err(WorkQueueError::NotFound(_))
        ));

        clock.store(now, Ordering::Relaxed);
        let token = Uuid::new_v4();
        let claim = reserve(token, 900).unwrap().unwrap();
        assert_eq!(claim.item.work_item_id, current.work_item_id);
        assert_eq!(claim.workspace_binding.as_ref().unwrap().claim_id, token);
        assert!(queue
            .find_claim_binding_by_workspace_order(lease)
            .unwrap()
            .is_none());

        token
    };

    let pvc_ready = WorkspacePvcReady {
        owner: owner.into(),
        project: project.into(),
        agent: "codex".into(),
        namespace: assignment.namespace.clone(),
        claim: assignment.claim.clone(),
        lease,
        branch: assignment.branch.clone(),
        head_sha: "3".repeat(40),
    };
    assert!(!queue.workspace_pvc_claim_completed(&pvc_ready).unwrap());
    let (job, pod) = (Uuid::new_v4(), Uuid::new_v4());
    assert!(queue
        .find_claim_binding_by_writer_job_uid(job)
        .unwrap()
        .is_none());
    let supervisor = pg("forge_workspace_supervisor");
    let grant_task = WorkspaceGrantTask {
        store: PgWriterGrants::new(DatabaseSessionFactory::new(supervisor.clone())),
        cluster: RunningWriter { lease, job, pod },
    };
    assert_eq!(grant_task.run(()).unwrap().delivered, 1);
    let restarted_queue = WorkQueueService::new(
        owner,
        [project.to_string()].into_iter().collect(),
        PgWorkQueueStore::new(agent_pg.clone(), VisibilityBoundary::Internal),
    )
    .unwrap();
    assert!(restarted_queue
        .workspace_pvc_claim_completed(&pvc_ready)
        .unwrap());
    assert!(restarted_queue
        .workspace_pvc_claim_completed(&pvc_ready)
        .unwrap());
    let binding = queue
        .find_claim_binding_by_workspace_order(lease)
        .unwrap()
        .unwrap();
    assert_eq!(binding.claim_id, token);
    assert_eq!(binding.writer_job_uid, Some(job));
    assert_eq!(
        queue.find_claim_binding_by_writer_job_uid(job).unwrap(),
        Some(binding.clone())
    );
    let before_retry = counts();
    assert_eq!(grant_task.run(()).unwrap().delivered, 1);
    assert_eq!(
        queue.find_claim_binding_by_workspace_order(lease).unwrap(),
        Some(binding.clone())
    );
    assert!(grant_task
        .store
        .execute(GrantStoreRequest::Bind {
            lease,
            job: Uuid::new_v4(),
            pod
        })
        .err()
        .unwrap()
        .contains("conflicting writer Job UID"));

    assert_eq!(counts(), before_retry);

    if path == ClaimPath::Production {
        return;
    }

    let candidate = BundleVerificationCompletion {
        source_lease: lease,
        verification_digest: "a".repeat(64),
        verified_by: "forge-ci-verifier".into(),
        candidate_commit: "3".repeat(40),
        candidate_tree: "2".repeat(40),
    };
    let outcome = json!({
        "status": "prepared",
        "checkout": {
            "attempt": {"scope": assignment.scope, "lease": lease, "main_revision": main},
            "assigned_branch": assignment.branch,
            "fetched_feature": "4".repeat(40),
            "checkpoint": "5".repeat(40),
            "candidate": candidate.candidate_commit,
            "candidate_tree": candidate.candidate_tree,
            "bundle": {"bytes": 4096, "sha256": "b".repeat(64)}
        }
    });
    let evidence = json!({
        "pod": {
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {
                "namespace": "cicd", "uid": pod,
                "ownerReferences": [{"apiVersion": "batch/v1", "kind": "Job", "uid": job, "controller": true}]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {"phase": "Succeeded", "containerStatuses": [{
                "name": "writer", "state": {"terminated": {
                    "exitCode": 0, "finishedAt": "2026-12-11T12:00:00Z", "message": outcome.to_string()
                }}
            }]}
        },
        "outcome": outcome,
    });
    assert!(matches!(
        grant_task
            .store
            .execute(GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence
            })
            .unwrap(),
        GrantStoreResult::Recorded(true)
    ));
    let handoff = installed_workspace_publish_handoff(agent_pg, assignment, holder)
        .unwrap()
        .run(candidate)
        .unwrap();
    let publish_uid = Uuid::new_v4();
    let publish_task = WorkspaceGrantTask {
        store: PgWriterGrants::new(DatabaseSessionFactory::new(supervisor)),
        cluster: RunningWriter {
            lease: handoff.lease.lease,
            job: publish_uid,
            pod: Uuid::new_v4(),
        },
    };
    assert_eq!(publish_task.run(()).unwrap().delivered, 1);
    let GrantStoreResult::VerifiedPublishReceipt(Some(receipt)) = publish_task
        .store
        .execute(GrantStoreRequest::VerifiedPublishReceipt {
            lease: handoff.lease.lease,
            job: publish_uid,
            pod: publish_task.cluster.pod,
        })
        .unwrap()
    else {
        panic!("publish order must carry the independently verified candidate");
    };
    let receipt: forge_work::worker::workspace_sync::VerifiedPublishReceipt =
        serde_json::from_value(receipt).unwrap();
    let tree = receipt.receipt.candidate_tree;
    let head = receipt.receipt.candidate;
    let advanced = queue
        .advance_workspace_claim(lease, head.clone(), tree.clone())
        .unwrap();
    let binding = queue
        .find_claim_binding_by_workspace_order(lease)
        .unwrap()
        .unwrap();
    assert_eq!(binding.claim_id, token);
    assert_eq!(binding.writer_job_uid, Some(job));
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
    let event_id = ready.clone().into_event().unwrap().event_id;
    let guardian = PgGuardianStore::new(pg("forge_coding_reconciler"), project);
    let MergeAdmission::Pending(admitted_policy) =
        guardian.admit_feature_merge(event_id, &ready).unwrap()
    else {
        panic!("expected the frozen policy for the unmerged candidate");
    };
    assert_eq!(
        frozen_feature_merge_policy_json(&admitted_policy)
            .unwrap()
            .0,
        stage_digest
    );
    let mut different_lease = ready.clone();
    different_lease.workspace.lease = Uuid::new_v4();
    let different_event = different_lease.clone().into_event().unwrap().event_id;
    assert!(matches!(
        guardian.admit_feature_merge(different_event, &different_lease),
        Err(forge_work::branch_guardian::GuardianError::InvalidEvent)
    ));
    let remote = RemotePullRequest {
        number: 101,
        head_branch: "feature/codex".into(),
        base_branch: "main".into(),
        head: Revision { oid: head, tree },
    };
    assert!(guard
        .resolve_for_orchestration(correlation, &ready.candidate_tree_sha, &ready.unit_test_run)
        .unwrap()
        .is_some());
    let unit = guard.resolve(&ready, &ready.unit_test_run).unwrap();
    let component = guard.resolve(&ready, &ready.component_test_report).unwrap();
    assert_eq!(
        policy
            .check(&ready, &remote, unit.as_ref(), component.as_ref())
            .unwrap()
            .pr_number(),
        101
    );
    let denial = match policy.check(&ready, &remote, None, component.as_ref()) {
        Err(denial) => denial,
        Ok(_) => panic!("a single report must not authorize merge"),
    };
    guardian
        .record_feature_merge_block(event_id, &ready, &denial)
        .unwrap();
    guardian
        .record_feature_merge_block(event_id, &ready, &denial)
        .unwrap();
    assert!(guardian
        .pending_merged_main(event_id, &ready)
        .unwrap()
        .is_none());

    let landed = MergedMain {
        previous_oid: "1".repeat(40),
        revision: Revision {
            oid: "4".repeat(40),
            tree: remote.head.tree.clone(),
        },
    };
    guardian
        .record_feature_merge(event_id, &ready, &policy.version, &landed)
        .unwrap();
    let restarted = PgGuardianStore::new(pg("forge_coding_reconciler"), project);
    assert!(matches!(
        restarted.admit_feature_merge(event_id, &ready),
        Ok(MergeAdmission::Settled)
    ));
    let pending = restarted
        .pending_merged_main(event_id, &ready)
        .unwrap()
        .unwrap();
    assert_eq!(pending.revision, landed.revision);
    assert_eq!(pending.previous_oid, landed.previous_oid);
    restarted
        .record_feature_merge(event_id, &ready, &policy.version, &landed)
        .unwrap();

    let repair_assignment = Assignment {
        scope: SyncScope {
            owner: owner.into(),
            project: project.into(),
            agent: "agy".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-agy-proxy-smoke-workspace".into(),
        branch: "feature/agy".into(),
    };
    let repair_holder = Uuid::new_v4();
    let repair_config = pg("forge_agent");
    let repair_store = forge_core::bootstrap::Registry::new()
        .register(
            register_workspace_store(
                repair_config.clone(),
                repair_assignment.clone(),
                repair_holder,
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    repair_store
        .desire(Target {
            sequence: 1,
            revision: main.clone(),
        })
        .unwrap();
    let repair_proxy =
        installed_workspace_proxy(repair_config, repair_assignment, repair_holder).unwrap();
    repair_proxy.run(()).unwrap();
    let source = repair_store.active_sync().unwrap().unwrap().lease;
    let (source_job, source_pod) = (Uuid::new_v4(), Uuid::new_v4());
    let grants = PgWriterGrants::new(DatabaseSessionFactory::new(pg(
        "forge_workspace_supervisor",
    )));
    assert!(matches!(
        grants
            .execute(GrantStoreRequest::Bind {
                lease: source,
                job: source_job,
                pod: source_pod,
            })
            .unwrap(),
        GrantStoreResult::Bound(Some(_))
    ));
    let conflict = json!({
        "status": "conflict",
        "conflict": {
            "feature_revision": "b".repeat(40),
            "main_revision": main,
            "paths": ["src/lib.rs"]
        }
    });
    let stop = json!({
        "pod": {
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {
                "namespace": "cicd", "uid": source_pod,
                "ownerReferences": [{"apiVersion": "batch/v1", "kind": "Job", "uid": source_job, "controller": true}]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {"phase": "Succeeded", "containerStatuses": [{
                "name": "writer", "state": {"terminated": {
                    "exitCode": 0, "finishedAt": "2026-12-11T12:00:00Z", "message": conflict.to_string()
                }}
            }]}
        },
        "outcome": conflict,
    });
    assert!(matches!(
        grants
            .execute(GrantStoreRequest::Record {
                lease: source,
                job: source_job,
                pod: source_pod,
                evidence: stop,
            })
            .unwrap(),
        GrantStoreResult::Recorded(true)
    ));
    repair_proxy.run(()).unwrap();
    let forge_work::worker::workspace_sync::Turn::RepairPending(repair) =
        repair_proxy.run(()).unwrap()
    else {
        panic!("the recorded conflict must produce a Repair order");
    };
    assert!(matches!(
        grants
            .execute(GrantStoreRequest::Bind {
                lease: repair.lease,
                job: Uuid::new_v4(),
                pod: Uuid::new_v4(),
            })
            .unwrap(),
        GrantStoreResult::Bound(Some(_))
    ));
}
