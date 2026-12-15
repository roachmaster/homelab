//! Disposable PG16 role-boundary and no-shortcut E2E seam test for migration `0099`
//! and `PgStage1EvidenceObserver` (Q14a-01, Option B PULL).
//!
//! Drives ONLY real production entrypoints end to end (raw SQL is used strictly for
//! read-back assertions and role-boundary denial proofs, never to seed the seam):
//!   PgWorkStore::submit -> installed_workspace_proxy_with_verifier(PgStage1EvidenceObserver)
//!   -> WorkQueueService::enqueue_backlog -> WorkerApi::claim (0098 reserve_workspace)
//!   -> WorkspaceGrantTask (writer_grant_with_claim + record_prepared)
//!   -> PgStage1EvidenceStore::append_evidence (unit + component)
//!   -> PgStage1EvidenceObserver yields BundleVerificationCompletion
//!   -> installed_workspace_proxy_with_verifier drives unmodified 8-arg
//!      record_verified_publish_receipt + PublishOrders admit
//!   -> ledger read-back assertion + negative cases (partial, mismatch, conflicting replay).
#![cfg(feature = "test-support")]

use forge_core::{io_client::IoClient, provider::Factory, task::Task};
use forge_postgres::boot::{
    installed_workspace_proxy_with_verifier, installed_workspace_publish_handoff,
    register_workspace_store, DatabaseSessionFactory, PgWriterGrants, PublishOrderObservation,
};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::stage1_evidence_observer::OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL;
use forge_postgres::{
    AdvertisedProfile, AdvertisedProject, PgConfig, PgSession, PgStage1EvidenceObserver,
    PgStage1EvidenceStore, PgWorkQueueStore, PgWorkStore, ReviewPolicy, WorkerApi,
};
use forge_work::kernel::{
    ArtifactBlob, Stage1EvidenceAppendInput, Stage1EvidenceRule, VisibilityBoundary,
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::{native_policy_matches, parse_work_config};
use forge_work::work_queue::{empty_metadata, BacklogEnqueueInput, WorkItemKind, WorkQueueService};
use forge_work::work_requests::SubmitRequest;
use forge_work::worker::workspace_sync::{
    Assignment, GrantClusterRequest, GrantClusterResult, GrantStoreRequest, GrantStoreResult,
    SyncOutcome, SyncScope, Target, Turn, VerificationLookup, WorkspaceGrantTask,
};
use forge_work::WorkAdmissionPort;
use serde_json::json;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::Arc;
use tokio_postgres::error::SqlState;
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

fn grant_coding_worker(cluster: &DisposablePostgresCluster, owner: &str, project: &str) {
    use forge_postgres::proxy::{Proxy, ProxyCommand, ProxyConfig};

    let token = Uuid::new_v4().simple().to_string();
    let path = cluster.root.join("q14a01-observer-proxy-token");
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

#[test]
fn pg16_observer_enforces_role_boundaries_and_drives_production_e2e_publish_seam() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let project = "homelab";
    cluster.enroll_kernel_principals(owner, project).unwrap();

    let pg = |user: &str| PgConfig {
        host: cluster.root.display().to_string(),
        user: user.into(),
        ..PgConfig::new(owner)
    };
    let agent_pg = pg("forge_agent");
    let verifier_pg = pg("forge_ci_verifier");
    let supervisor_pg = pg("forge_workspace_supervisor");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // 1. Production coding task admission (PgWorkStore -> orchestrations + Stage-1 policy binding).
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
        Arc::new(DatabaseSessionFactory::new(agent_pg.clone())),
        owner,
        vec![project.into()],
        config.max_pending,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&config)
    .unwrap()
    .with_kernel_dual_write(true);
    let main_rev = "1".repeat(40);
    let admitted = admission
        .submit(&SubmitRequest {
            workflow_policy_id: None,
            delivery_admission: None,
            project_alias: project.into(),
            base_revision: main_rev.clone(),
            mode: "implement".into(),
            agent_profile: "codex-primary".into(),
            recipe_digest: config
                .resolve_recipe("codex-primary", "implement")
                .unwrap()
                .digest,
            prompt: "Verify Q14a-01 Postgres Stage-1 observer seam".into(),
            acceptance_criteria: "Both Stage-1 attestations drive verified publish".into(),
            idempotency_key: "q14a01-observer-seam".into(),
            auto_repair: false,
            workflow_policy_digest: Some(root_policy.clone()),
            workflow_snapshot: Some(snapshot),
            actor: Actor::new(ActorKind::Operator, "operator"),
            task_kind: "feature".into(),
            defect: None,
        })
        .unwrap();
    let correlation = admitted.task.task_id;

    // 2. Installed workspace proxy (wired with PgStage1EvidenceObserver) admits Sync order.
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
    let holder = assignment.coordinator_id().unwrap();
    let workspace = forge_core::bootstrap::Registry::new()
        .register(register_workspace_store(agent_pg.clone(), assignment.clone(), holder).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    workspace
        .desire(Target {
            sequence: 1,
            revision: main_rev.clone(),
        })
        .unwrap();
    let observer = PgStage1EvidenceObserver::new(agent_pg.clone()).unwrap();
    let proxy = installed_workspace_proxy_with_verifier(
        agent_pg.clone(),
        assignment.clone(),
        holder,
        observer.clone(),
    )
    .unwrap();
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));
    let source_lease = workspace.active_sync().unwrap().unwrap().lease;

    // 3. Production claim path: enqueue work item -> WorkerApi::claim reserves active 0098 claim.
    let queue = WorkQueueService::new(
        owner,
        [project.to_string()].into_iter().collect(),
        PgWorkQueueStore::new(agent_pg.clone(), VisibilityBoundary::Internal),
    )
    .unwrap();
    queue
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: project.into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: Some(correlation),
            parent_work_item_id: None,
            work_key: None,
            work_kind: WorkItemKind::Feature,
            title: "Q14a-01 active claim".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec![],
            explicit_dependencies: vec![],
            policy_digest: Some(root_policy),
            idempotency_key: None,
            metadata: empty_metadata(),
            now_unix_ms: 0,
        })
        .unwrap();
    grant_coding_worker(&cluster, owner, project);
    let mut worker = WorkerApi::new(
        PgSession::connect(pg("forge_coding_worker"))
            .unwrap()
            .with_kernel_dual_write(true),
    );
    let incarnation = Uuid::new_v4();
    worker
        .advertise(
            "q14a01-worker",
            incarnation,
            &[AdvertisedProject {
                alias: project.into(),
                base_revision: Some(main_rev.clone()),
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
    let claimed = worker
        .claim("q14a01-worker", incarnation, &["codex-primary".into()])
        .unwrap()
        .expect("worker must claim work item with active 0098 workspace reservation");
    assert_eq!(claimed.task_id, correlation.to_string());

    // 4. Supervisor binds writer Job+Pod via writer_grant_with_claim, then records `prepared`
    //    + VerificationBundle => `bundle_ready` in forge_agent.workspace_verification_inputs.
    let (job_uid, pod_uid) = (Uuid::new_v4(), Uuid::new_v4());
    let grant_task = WorkspaceGrantTask {
        store: PgWriterGrants::new(DatabaseSessionFactory::new(supervisor_pg)),
        cluster: RunningWriter {
            lease: source_lease,
            job: job_uid,
            pod: pod_uid,
        },
    };
    assert_eq!(grant_task.run(()).unwrap().delivered, 1);

    let candidate_commit = "3".repeat(40);
    let candidate_tree = "4".repeat(40);
    let prepared_outcome = json!({
        "status": "prepared",
        "checkout": {
            "attempt": {"scope": assignment.scope, "lease": source_lease, "main_revision": main_rev},
            "assigned_branch": assignment.branch,
            "fetched_feature": "2".repeat(40),
            "checkpoint": "5".repeat(40),
            "candidate": candidate_commit,
            "candidate_tree": candidate_tree,
            "bundle": {"bytes": 4096, "sha256": "b".repeat(64)}
        }
    });
    let evidence = json!({
        "pod": {
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {
                "namespace": "cicd", "uid": pod_uid,
                "ownerReferences": [{"apiVersion": "batch/v1", "kind": "Job", "uid": job_uid, "controller": true}]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {"phase": "Succeeded", "containerStatuses": [{
                "name": "writer", "state": {"terminated": {
                    "exitCode": 0, "finishedAt": "2026-12-15T12:00:00Z", "message": prepared_outcome.to_string()
                }}
            }]}
        },
        "outcome": prepared_outcome,
    });
    assert!(matches!(
        grant_task
            .store
            .execute(GrantStoreRequest::Record {
                lease: source_lease,
                job: job_uid,
                pod: pod_uid,
                evidence
            })
            .unwrap(),
        GrantStoreResult::Recorded(true)
    ));

    // 5. Role-boundary proofs for migration 0099:
    //    - Non-workspace roles cannot EXECUTE observe_active_workspace_stage1_evidence (42501).
    //    - forge_agent STILL cannot SELECT workspace_verification_inputs or workspace_job_orders directly (42501).
    //    - forge_agent without internal kernel RLS scope cannot call the lookup function (42501).
    rt.block_on(async {
        for forbidden_role in [
            "forge_coding_worker",
            "forge_coding_reconciler",
            "forge_workspace_supervisor",
            "forge_ci_verifier",
        ] {
            let client = cluster.connect(forbidden_role).await.unwrap();
            let err = client
                .query(
                    OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL,
                    &[&owner, &project, &"codex", &source_lease, &main_rev],
                )
                .await
                .unwrap_err();
            assert_eq!(
                err.code(),
                Some(&SqlState::INSUFFICIENT_PRIVILEGE),
                "role {forbidden_role} must be denied EXECUTE on M0099 lookup"
            );
        }

        let agent_client = cluster.connect("forge_agent").await.unwrap();
        for forbidden_tbl in [
            "SELECT * FROM forge_agent.workspace_verification_inputs",
            "SELECT * FROM forge_agent.workspace_job_orders",
        ] {
            let err = agent_client.query(forbidden_tbl, &[]).await.unwrap_err();
            assert_eq!(
                err.code(),
                Some(&SqlState::INSUFFICIENT_PRIVILEGE),
                "forge_agent must hold zero direct SELECT on `{forbidden_tbl}`"
            );
        }

        // Calling M0099 lookup as forge_agent without bound owner/internal GUCs fails closed (42501).
        let err = agent_client
            .query(
                OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL,
                &[&owner, &project, &"codex", &source_lease, &main_rev],
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), Some(&SqlState::INSUFFICIENT_PRIVILEGE));
    });

    // Helper: read current orchestration CAS head (raw SQL read-only assertion).
    let read_head = || -> (i64, i64) {
        rt.block_on(async {
            let reader = cluster.connect("postgres").await.unwrap();
            let row = reader
                .query_one(
                    "SELECT version, last_seq FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                    &[&correlation],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        })
    };

    let lookup = VerificationLookup {
        assignment: assignment.clone(),
        source_lease,
        main_revision: main_rev.clone(),
    };
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // 6. Negative case 1 (single attestation): append unit_test_run ONLY -> observer yields None.
    let stage1_verifier = PgStage1EvidenceStore::new(verifier_pg, project);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (ver, seq) = read_head();
    let unit_body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": "unit",
        "execution_profile": "stage1",
        "candidate_tree_sha": candidate_tree,
        "result": "passed",
    }))
    .unwrap();
    let unit_receipt = stage1_verifier
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id: correlation,
            expected_version: ver,
            expected_last_seq: seq,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{source_lease}/unit"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{source_lease}/unit"),
            evidence_rule: Stage1EvidenceRule::UnitTestRun,
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: candidate_tree.clone(),
            artifact: ArtifactBlob::from_bytes("application/json", unit_body).unwrap(),
            now_unix_ms: now_ms,
        })
        .unwrap();
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // 7. Negative case 2 (digest / candidate_tree mismatch): component attestation on wrong tree -> None.
    let wrong_tree = "e".repeat(40);
    let wrong_comp_body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": "component",
        "execution_profile": "stage1",
        "candidate_tree_sha": wrong_tree,
        "result": "passed",
    }))
    .unwrap();
    let wrong_comp_receipt = stage1_verifier
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id: correlation,
            expected_version: unit_receipt.version,
            expected_last_seq: unit_receipt.seq,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{source_lease}/component-mismatch"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{source_lease}/component-mismatch"),
            evidence_rule: Stage1EvidenceRule::ComponentTestReport,
            suite: "component".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: wrong_tree,
            artifact: ArtifactBlob::from_bytes("application/json", wrong_comp_body).unwrap(),
            now_unix_ms: now_ms + 1_000,
        })
        .unwrap();
    assert_eq!(observer.execute(lookup.clone()).unwrap(), None);
    assert_eq!(proxy.run(()).unwrap(), Turn::Sync(SyncOutcome::Pending));

    // 8. Append matching component_test_report attestation -> observer yields completion ->
    //    proxy drives unmodified 8-arg record_verified_publish_receipt + PublishOrders admit!
    let comp_body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": "component",
        "execution_profile": "stage1",
        "candidate_tree_sha": candidate_tree,
        "result": "passed",
    }))
    .unwrap();
    let _comp_receipt = stage1_verifier
        .append_evidence(&Stage1EvidenceAppendInput {
            correlation_id: correlation,
            expected_version: wrong_comp_receipt.version,
            expected_last_seq: wrong_comp_receipt.seq,
            sub_event_id: Uuid::new_v4(),
            node_name: "forge-ci-service".into(),
            claimed_actor_id: None,
            idempotency_key: format!("stage1/{source_lease}/component"),
            causation_ids: vec![],
            stage: "stage1_verify".into(),
            locator: format!("stage1/{source_lease}/component"),
            evidence_rule: Stage1EvidenceRule::ComponentTestReport,
            suite: "component".into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: candidate_tree.clone(),
            artifact: ArtifactBlob::from_bytes("application/json", comp_body).unwrap(),
            now_unix_ms: now_ms + 2_000,
        })
        .unwrap();

    let completion = observer
        .execute(lookup.clone())
        .unwrap()
        .expect("observer must yield BundleVerificationCompletion for correlated Stage-1 pair");
    assert_eq!(completion.source_lease, source_lease);
    assert_eq!(completion.verified_by, "forge-ci-verifier");
    assert_eq!(completion.candidate_commit, candidate_commit);
    assert_eq!(completion.candidate_tree, candidate_tree);

    let turn = proxy.run(()).unwrap();
    let Turn::PublishPending(publish_lease) = turn else {
        panic!("expected Turn::PublishPending after correlated Stage-1 evidence, got: {turn:?}");
    };
    assert_eq!(publish_lease.assignment, assignment);
    assert_eq!(publish_lease.main_revision, main_rev);

    // 9. Ledger & receipt read-back assertions (raw SQL read-only).
    rt.block_on(async {
        let reader = cluster.connect("postgres").await.unwrap();
        let receipt_row = reader
            .query_one(
                "SELECT receipt_id, verification_digest, verified_by, target_ref,
                        checkout ->> 'candidate', checkout ->> 'candidate_tree'
                   FROM forge_kernel.workspace_publish_receipts
                  WHERE source_lease = $1",
                &[&source_lease],
            )
            .await
            .unwrap();
        assert_eq!(
            receipt_row.get::<_, Uuid>(0),
            publish_lease.verification_receipt_id
        );
        assert_eq!(
            receipt_row.get::<_, String>(1),
            completion.verification_digest
        );
        assert_eq!(receipt_row.get::<_, String>(2), "forge-ci-verifier");
        assert_eq!(receipt_row.get::<_, String>(3), "refs/heads/feature/codex");
        assert_eq!(receipt_row.get::<_, String>(4), candidate_commit);
        assert_eq!(receipt_row.get::<_, String>(5), candidate_tree);

        let order_row = reader
            .query_one(
                "SELECT intent ->> 'kind',
                        intent #>> '{publish,receipt_id}',
                        intent #>> '{publish,verification_digest}'
                   FROM forge_agent.workspace_job_orders
                  WHERE lease = $1",
                &[&publish_lease.lease],
            )
            .await
            .unwrap();
        assert_eq!(order_row.get::<_, String>(0), "Publish");
        assert_eq!(
            order_row.get::<_, String>(1),
            publish_lease.verification_receipt_id.to_string()
        );
        assert_eq!(
            order_row.get::<_, String>(2),
            completion.verification_digest
        );
    });

    // 10. Negative case 3 (conflicting replay): rejected at DB boundary by unmodified 0089.
    let handoff = installed_workspace_publish_handoff(agent_pg, assignment, holder).unwrap();
    let mut conflicting = completion.clone();
    conflicting.verification_digest = "f".repeat(64);
    let replay_err = handoff.run(conflicting).unwrap_err();
    assert!(
        replay_err.contains("already exists with different digest"),
        "expected M0089 conflicting replay rejection, got: {replay_err}"
    );

    // Idempotent replay with the exact same completion succeeds with the same receipt_id.
    let idempotent = handoff.run(completion).unwrap();
    assert_eq!(idempotent.receipt_id, publish_lease.verification_receipt_id);
    assert!(matches!(
        idempotent.observation,
        PublishOrderObservation::Pending { .. }
    ));

    // 11. Negative case 4 (non-active/advanced claim): once the claim leaves in_progress
    //     (and lease_token is cleared), observer MUST fail closed and return None.
    let advanced = queue
        .advance_workspace_claim(source_lease, candidate_commit, candidate_tree)
        .unwrap();
    assert_eq!(
        advanced.work_state,
        forge_work::work_queue::WorkState::Stage1Verify
    );
    assert_eq!(observer.execute(lookup).unwrap(), None);
}
