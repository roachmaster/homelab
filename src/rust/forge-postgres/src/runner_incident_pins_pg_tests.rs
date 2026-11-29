//! Executable SQL/PostgreSQL regression pins for lived incidents I-1 and I-2
//! at their owning layers over a disposable PostgreSQL 16 cluster.
use super::*;
use crate::{
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    reconciler::ReconcilerApi,
    worker::{AdvertisedProfile, AdvertisedProject, Claim, ResultManifest, StopProof, WorkerApi},
};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_api::{decode, WorkDestination};
use forge_work::work_config::native_policy_matches;
use forge_work::work_requests::ResumeRequest;
use forge_work::WorkAdmissionPort;

fn stopped(claim: &Claim) -> StopProof {
    StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    }
}

fn pg_for(cluster: &DisposablePostgresCluster, owner: &str, user: &str) -> PgConfig {
    let mut pg = PgConfig::new(owner);
    pg.host = cluster.root.to_string_lossy().into_owned();
    pg.user = user.into();
    pg
}

#[test]
fn i1a_record_stop_and_coordinator_escalation_preserves_plan_artifact() {
    if !pg16_available() {
        assert_ne!(
            std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref(),
            Ok("1")
        );
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut cluster = DisposablePostgresCluster::start().unwrap();

    let mut config = forge_work::work_config::parse_work_config(&json!({
        "owner": "incident-i1a-fixture",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "codex-author",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1",
        "delivery_enabled": false
    }))
    .unwrap();
    config.delivery_repair_projects.clear();
    config.delivery_repair_authors.clear();

    let pg = pg_for(&cluster, &config.owner, "forge_agent");
    let normal = create_work_service(&config, &pg).unwrap();
    let snapshot = config
        .project_workflow("homelab")
        .unwrap()
        .for_author("codex-author")
        .unwrap()
        .snapshot(&config, &config.repair_policy, &native_policy_matches)
        .unwrap();
    let submit = decode(
        WorkDestination::Submit,
        "incident-i1a",
        &json!({
            "kind": "work_submit",
            "request_id": "incident-i1a",
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "plan",
            "agent_profile": "codex-author",
            "prompt": "Plan before workspace mismatch stop",
            "acceptance_criteria": "Prior plan artifact remains preserved on escalation",
            "idempotency_key": "i1a-plan-task",
            "workflow_policy_digest": snapshot["policy_digest"],
        }),
    )
    .unwrap();
    let (_, reply) = normal
        .service
        .dispatch(WorkDestination::Submit, "incident-i1a", submit, None)
        .unwrap();
    let task_id = Uuid::parse_str(reply["event"]["task_id"].as_str().unwrap()).unwrap();

    runtime
        .block_on(cluster.grant_worker(
            &config.owner,
            "homelab",
            "codex-author",
            &["plan", "implement"],
            "forge_coding_worker",
        ))
        .unwrap();

    let worker_pg = pg_for(&cluster, &config.owner, "forge_coding_worker");
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let incarnation = Uuid::new_v4();
    let policy_digest = config
        .resolve_recipe("codex-author", "plan")
        .unwrap()
        .policy_digest
        .unwrap();
    worker
        .advertise(
            "incident-worker",
            incarnation,
            &[AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some("a".repeat(40)),
            }],
            &[AdvertisedProfile {
                alias: "codex-author".into(),
                backend: "codex".into(),
                model: "gpt-5".into(),
                modes: vec!["plan".into(), "implement".into()],
            }],
            &policy_digest,
        )
        .unwrap();

    let reconciler_pg = pg_for(&cluster, &config.owner, "forge_coding_reconciler");
    let mut reconciler = ReconcilerApi::new(PgSession::connect(reconciler_pg).unwrap());

    let attempt1 = worker
        .claim("incident-worker", incarnation, &["codex-author".into()])
        .unwrap()
        .unwrap();
    let plan_text = "Prior approved plan artifact";
    let plan_sha = forge_work::canonical::sha256_hex(plan_text.as_bytes());
    worker.append_result(&attempt1, 0, plan_text).unwrap();
    worker
        .publish(
            &attempt1,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: plan_sha,
                byte_count: plan_text.len() as i64,
                chunk_count: 1,
            }),
            None,
            "Published prior plan artifact",
            &stopped(&attempt1),
            None,
        )
        .unwrap()
        .unwrap();
    let recovery1 = reconciler
        .pending_reconciliations(64)
        .unwrap()
        .into_iter()
        .find(|lease| lease.attempt_id == attempt1.attempt_id)
        .unwrap();
    reconciler
        .reconcile(&recovery1, &"d".repeat(64), &stopped(&attempt1))
        .unwrap();

    // Queue attempt #2 on the same task with a resume workspace digest so a
    // running attempt exists to receive record_stop(..., "scope_stopped").
    let resume_digest = "e".repeat(64);
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_agent.coding_tasks \
                 SET status = 'queued', resume_workspace_digest = $2, updated_at = clock_timestamp() \
                 WHERE owner_id = $1 AND project_alias = 'homelab' AND id = $3",
                &[&config.owner, &resume_digest, &task_id],
            )
            .await
            .unwrap();
    });

    let attempt2 = worker
        .claim("incident-worker", incarnation, &["codex-author".into()])
        .unwrap()
        .unwrap();
    assert_eq!(attempt2.task_id, task_id.to_string());
    assert_eq!(
        attempt2.resume_workspace_digest.as_deref(),
        Some(resume_digest.as_str())
    );

    worker
        .record_stop(
            &attempt2,
            &stopped(&attempt2),
            "Worker lost publication certainty; review is required.",
            "scope_stopped",
        )
        .unwrap();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let status: String = admin
            .query_one(
                "SELECT status FROM forge_agent.coding_tasks WHERE id = $1",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(status, "needs_reconcile");

        let ev = admin
            .query_one(
                "SELECT event_kind, payload FROM forge_agent.coding_events \
                 WHERE task_id = $1 AND event_kind = 'needs_reconcile' \
                 ORDER BY sequence DESC LIMIT 1",
                &[&task_id],
            )
            .await
            .unwrap();
        assert_eq!(ev.get::<_, String>("event_kind"), "needs_reconcile");
        let payload: Value = ev.get("payload");
        assert_eq!(payload["reason"], "stopped_without_publication");
        assert_eq!(payload["cause"], "scope_stopped");
        assert_eq!(payload["actor"]["kind"], "worker");
        assert_eq!(payload["actor"]["id"], "incident-worker");
    });

    let flow = build_workflow_store(&config, &pg).unwrap();
    let _ = flow.claim("incident-coordinator").unwrap();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let wf = admin
            .query_one(
                "SELECT phase, enabled, escalation_reason FROM forge_agent.coding_workflows \
                 WHERE owner_id = $1 AND root_task_id = $2",
                &[&config.owner, &task_id],
            )
            .await
            .unwrap();
        assert_eq!(wf.get::<_, String>("phase"), "escalated");
        assert!(!wf.get::<_, bool>("enabled"));
        assert_eq!(
            wf.get::<_, String>("escalation_reason"),
            "Agent stopped: needs_reconcile"
        );

        let chunk = admin
            .query_one(
                "SELECT count(*) OVER () AS chunk_count, content \
                 FROM forge_agent.coding_result_chunks \
                 WHERE owner_id = $1 AND project_alias = 'homelab' AND task_id = $2 AND attempt_id = $3",
                &[&config.owner, &task_id, &attempt1.attempt_id],
            )
            .await
            .unwrap();
        assert_eq!(chunk.get::<_, i64>("chunk_count"), 1);
        assert_eq!(chunk.get::<_, String>("content"), plan_text);

        let completed_events: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_events \
                 WHERE task_id = $1 AND event_kind = 'completed'",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(completed_events, 0);
    });

    cluster.stop();
}

#[test]
fn i1b_cancelled_task_resume_surface_pins_all_three_branches() {
    if !pg16_available() {
        assert_ne!(
            std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref(),
            Ok("1")
        );
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut cluster = DisposablePostgresCluster::start().unwrap();

    let mut config = forge_work::work_config::parse_work_config(&json!({
        "owner": "incident-i1b-fixture",
        "allowed_projects": ["homelab", "standalone"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "codex-author",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1",
        "delivery_enabled": false
    }))
    .unwrap();
    config.delivery_repair_projects.clear();
    config.delivery_repair_authors.clear();

    let pg = pg_for(&cluster, &config.owner, "forge_agent");
    let normal = create_work_service(&config, &pg).unwrap();
    let store = pg_work_store(&config, &pg).unwrap();
    let plan_recipe = config.resolve_recipe("codex-author", "plan").unwrap();
    let impl_recipe = config.resolve_recipe("codex-author", "implement").unwrap();

    // Case 1: workflow-bound task (workflow_required = true) in status = 'cancelled'
    let snapshot = config
        .project_workflow("homelab")
        .unwrap()
        .for_author("codex-author")
        .unwrap()
        .snapshot(&config, &config.repair_policy, &native_policy_matches)
        .unwrap();
    let submit1 = decode(
        WorkDestination::Submit,
        "i1b-case1",
        &json!({
            "kind": "work_submit",
            "request_id": "i1b-case1",
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "plan",
            "agent_profile": "codex-author",
            "prompt": "Workflow task cancelled before resume",
            "acceptance_criteria": "Rejected as not_reviewable",
            "idempotency_key": "i1b-wf-cancelled",
            "workflow_policy_digest": snapshot["policy_digest"],
        }),
    )
    .unwrap();
    let (_, r1) = normal
        .service
        .dispatch(WorkDestination::Submit, "i1b-case1", submit1, None)
        .unwrap();
    let t1 = Uuid::parse_str(r1["event"]["task_id"].as_str().unwrap()).unwrap();
    let (rev1, events_before1) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_agent.coding_tasks \
                 SET status = 'cancelled', cancelled_at = clock_timestamp(), \
                     revision = revision + 1, updated_at = clock_timestamp() \
                 WHERE id = $1",
                &[&t1],
            )
            .await
            .unwrap();
        let row = admin
            .query_one(
                "SELECT workflow_required, revision, \
                 (SELECT count(*) FROM forge_agent.coding_events WHERE task_id = $1) AS evs \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t1],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>("workflow_required"));
        (row.get::<_, i64>("revision"), row.get::<_, i64>("evs"))
    });
    let err1 = store
        .resume(&ResumeRequest {
            project_alias: "homelab".into(),
            task_id: t1,
            expected_revision: rev1,
            idempotency_key: "i1b-resume-case1".into(),
            agent_profile: "codex-author".into(),
            reconciliation_receipt_id: Uuid::new_v4(),
            note: String::new(),
            allowed_modes: vec!["plan".into(), "implement".into()],
            recipe_digest: plan_recipe.digest.clone(),
            actor: Actor::new(ActorKind::Operator, config.owner.clone()),
        })
        .unwrap_err();
    assert!(
        matches!(err1, WorkError::Rejected { status: 409, ref code } if code == "not_reviewable"),
        "expected 409 not_reviewable, got {err1:?}"
    );
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT status, \
                 (SELECT count(*) FROM forge_agent.coding_events WHERE task_id = $1) AS evs \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t1],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>("status"), "cancelled");
        assert_eq!(row.get::<_, i64>("evs"), events_before1);
    });

    // Case 2: non-workflow cancelled task with latest_attempt_id IS NULL
    let submit2 = decode(
        WorkDestination::Submit,
        "i1b-case2",
        &json!({
            "kind": "work_submit",
            "request_id": "i1b-case2",
            "project_alias": "standalone",
            "base_revision": "a".repeat(40),
            "mode": "implement",
            "agent_profile": "codex-author",
            "prompt": "Standalone cancelled task without attempts",
            "acceptance_criteria": "Rejected as reconcile_required",
            "idempotency_key": "i1b-standalone-no-attempt",
        }),
    )
    .unwrap();
    let (_, r2) = normal
        .service
        .dispatch(WorkDestination::Submit, "i1b-case2", submit2, None)
        .unwrap();
    let t2 = Uuid::parse_str(r2["event"]["task_id"].as_str().unwrap()).unwrap();
    let (rev2, events_before2) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_agent.coding_tasks \
                 SET status = 'cancelled', cancelled_at = clock_timestamp(), \
                     revision = revision + 1, updated_at = clock_timestamp() \
                 WHERE id = $1",
                &[&t2],
            )
            .await
            .unwrap();
        let row = admin
            .query_one(
                "SELECT workflow_required, latest_attempt_id, revision, \
                 (SELECT count(*) FROM forge_agent.coding_events WHERE task_id = $1) AS evs \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t2],
            )
            .await
            .unwrap();
        assert!(!row.get::<_, bool>("workflow_required"));
        assert!(row.get::<_, Option<Uuid>>("latest_attempt_id").is_none());
        (row.get::<_, i64>("revision"), row.get::<_, i64>("evs"))
    });
    let err2 = store
        .resume(&ResumeRequest {
            project_alias: "standalone".into(),
            task_id: t2,
            expected_revision: rev2,
            idempotency_key: "i1b-resume-case2".into(),
            agent_profile: "codex-author".into(),
            reconciliation_receipt_id: Uuid::new_v4(),
            note: String::new(),
            allowed_modes: vec!["plan".into(), "implement".into()],
            recipe_digest: impl_recipe.digest.clone(),
            actor: Actor::new(ActorKind::Operator, config.owner.clone()),
        })
        .unwrap_err();
    assert!(
        matches!(err2, WorkError::Rejected { status: 409, ref code } if code == "reconcile_required"),
        "expected 409 reconcile_required, got {err2:?}"
    );
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT status, \
                 (SELECT count(*) FROM forge_agent.coding_events WHERE task_id = $1) AS evs \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t2],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>("status"), "cancelled");
        assert_eq!(row.get::<_, i64>("evs"), events_before2);
    });

    // Case 3: non-workflow cancelled task with a stopped attempt + matching
    // coding_reconciliation_receipts row succeeds, restores queued, clears cancelled_at.
    let submit3 = decode(
        WorkDestination::Submit,
        "i1b-case3",
        &json!({
            "kind": "work_submit",
            "request_id": "i1b-case3",
            "project_alias": "standalone",
            "base_revision": "a".repeat(40),
            "mode": "implement",
            "agent_profile": "codex-author",
            "prompt": "Standalone cancelled task with stopped reconciled attempt",
            "acceptance_criteria": "Resumes to queued and clears cancelled_at",
            "idempotency_key": "i1b-standalone-reconciled",
        }),
    )
    .unwrap();
    let (_, r3) = normal
        .service
        .dispatch(WorkDestination::Submit, "i1b-case3", submit3, None)
        .unwrap();
    let t3 = Uuid::parse_str(r3["event"]["task_id"].as_str().unwrap()).unwrap();

    runtime
        .block_on(cluster.grant_worker(
            &config.owner,
            "standalone",
            "codex-author",
            &["plan", "implement"],
            "forge_coding_worker",
        ))
        .unwrap();

    let worker_pg = pg_for(&cluster, &config.owner, "forge_coding_worker");
    let mut worker = WorkerApi::new(PgSession::connect(worker_pg).unwrap());
    let incarnation = Uuid::new_v4();
    let policy_digest = impl_recipe.policy_digest.as_deref().unwrap();
    worker
        .advertise(
            "i1b-worker",
            incarnation,
            &[AdvertisedProject {
                alias: "standalone".into(),
                base_revision: Some("a".repeat(40)),
            }],
            &[AdvertisedProfile {
                alias: "codex-author".into(),
                backend: "codex".into(),
                model: "gpt-5".into(),
                modes: vec!["plan".into(), "implement".into()],
            }],
            policy_digest,
        )
        .unwrap();

    let claim3 = worker
        .claim("i1b-worker", incarnation, &["codex-author".into()])
        .unwrap()
        .unwrap();
    assert_eq!(claim3.task_id, t3.to_string());
    worker
        .record_stop(
            &claim3,
            &stopped(&claim3),
            "Stopped before operator cancellation",
            "scope_stopped",
        )
        .unwrap();

    let reconciler_pg = pg_for(&cluster, &config.owner, "forge_coding_reconciler");
    let mut reconciler = ReconcilerApi::new(PgSession::connect(reconciler_pg).unwrap());
    let recovery3 = reconciler
        .pending_reconciliations(64)
        .unwrap()
        .into_iter()
        .find(|lease| lease.attempt_id == claim3.attempt_id)
        .unwrap();
    let receipt_str = reconciler
        .reconcile(&recovery3, &"d".repeat(64), &stopped(&claim3))
        .unwrap();
    let receipt_id3 = Uuid::parse_str(&receipt_str).unwrap();

    // Mark t3 cancelled without incrementing revision so task_revision stays
    // aligned with the reconciliation receipt (while already > 1).
    let rev3 = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "UPDATE forge_agent.coding_tasks \
                 SET status = 'cancelled', cancelled_at = clock_timestamp(), \
                     updated_at = clock_timestamp() \
                 WHERE id = $1",
                &[&t3],
            )
            .await
            .unwrap();
        let row = admin
            .query_one(
                "SELECT revision, latest_attempt_id, cancelled_at IS NOT NULL AS has_cancelled_at \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t3],
            )
            .await
            .unwrap();
        assert_eq!(
            row.get::<_, Option<Uuid>>("latest_attempt_id"),
            Some(claim3.attempt_id)
        );
        assert!(row.get::<_, bool>("has_cancelled_at"));
        row.get::<_, i64>("revision")
    });

    let outcome = store
        .resume(&ResumeRequest {
            project_alias: "standalone".into(),
            task_id: t3,
            expected_revision: rev3,
            idempotency_key: "i1b-resume-case3".into(),
            agent_profile: "codex-author".into(),
            reconciliation_receipt_id: receipt_id3,
            note: "Pinned cancelled resume path".into(),
            allowed_modes: vec!["plan".into(), "implement".into()],
            recipe_digest: impl_recipe.digest.clone(),
            actor: Actor::new(ActorKind::Operator, config.owner.clone()),
        })
        .unwrap();
    assert_eq!(outcome.task.status, "queued");
    assert_eq!(outcome.task.revision, rev3 + 1);

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT status, cancelled_at IS NULL AS cleared, revision, \
                 (SELECT count(*) FROM forge_agent.coding_events \
                  WHERE task_id = $1 AND event_kind = 'resumed') AS resumed_count \
                 FROM forge_agent.coding_tasks WHERE id = $1",
                &[&t3],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>("status"), "queued");
        assert!(row.get::<_, bool>("cleared"));
        assert_eq!(row.get::<_, i64>("revision"), rev3 + 1);
        assert_eq!(row.get::<_, i64>("resumed_count"), 1);
    });

    cluster.stop();
}

#[test]
fn i2_external_release_and_both_coordinator_11_sibling_cascades() {
    if !pg16_available() {
        assert_ne!(
            std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").as_deref(),
            Ok("1")
        );
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut cluster = DisposablePostgresCluster::start().unwrap();

    // Part A/B/C1: External workflow + 11 open siblings on the shared cluster
    let ext_config = forge_work::work_config::parse_work_config(&json!({
        "owner": "external-incident-fixture",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "identity_protocol": "content-v2",
        "profiles": {
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            }
        },
        "external_workflows": {
            "homelab": {
                "author_profile": "muse-db-primary",
                "reviewer_profile": "codex-primary"
            }
        }
    }))
    .unwrap();
    let ext_pg = pg_for(&cluster, &ext_config.owner, "forge_agent");
    let ext_normal = create_work_service(&ext_config, &ext_pg).unwrap();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .batch_execute(
                "CREATE ROLE fixture_muse LOGIN; \
                 INSERT INTO forge_external_agent.scope_grants \
                 (external_role, service_role, owner_id, project_alias, profile_alias, enabled) \
                 VALUES ('fixture_muse', 'forge_agent', 'external-incident-fixture', 'homelab', 'muse-db-primary', true); \
                 GRANT CONNECT ON DATABASE forge_agent TO fixture_muse; \
                 GRANT USAGE ON SCHEMA forge_external_agent_api TO fixture_muse; \
                 GRANT EXECUTE ON FUNCTION \
                 forge_external_agent_api.advertise(text, text, text), \
                 forge_external_agent_api.claim(text, text), \
                 forge_external_agent_api.release(uuid, integer, uuid) \
                 TO fixture_muse;",
            )
            .await
            .unwrap();
    });

    let ext_digest = ext_config
        .external_workflow("homelab")
        .unwrap()
        .snapshot(&ext_config, &ext_config.native_policy_ref())
        .unwrap()["policy_digest"]
        .clone();
    let ext_submit = decode(
        WorkDestination::Submit,
        "i2-ext",
        &json!({
            "kind": "work_submit",
            "request_id": "i2-ext",
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "plan",
            "agent_profile": "muse-db-primary",
            "prompt": "External workflow root task",
            "acceptance_criteria": "Pin release() and 11-sibling cancel cascade",
            "idempotency_key": "i2-ext-root",
            "workflow_policy_digest": ext_digest,
        }),
    )
    .unwrap();
    let (_, ext_reply) = ext_normal
        .service
        .dispatch(WorkDestination::Submit, "i2-ext", ext_submit, None)
        .unwrap();
    let ext_root_task_id =
        Uuid::parse_str(ext_reply["event"]["task_id"].as_str().unwrap()).unwrap();

    let (ext_workflow_id, ext_sibling_ids) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let workflow_id: Uuid = admin
            .query_one(
                "SELECT workflow_id FROM forge_external_workflow.tasks WHERE task_id = $1",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);

        let mut siblings = Vec::with_capacity(11);
        for idx in 0..11 {
            let sibling_id = Uuid::new_v4();
            let idem = format!("i2-ext-sibling-{idx}");
            let intent_digest = forge_work::canonical::sha256_hex(idem.as_bytes());
            admin
                .execute(
                    "INSERT INTO forge_agent.coding_tasks ( \
                     owner_id, project_alias, id, idempotency_key, intent_digest, \
                     base_revision, mode, agent_profile, prompt, acceptance_criteria, \
                     pinned_recipe, recipe_digest, workflow_required, workflow_id, review_required) \
                     SELECT owner_id, project_alias, $2, $3, $4, \
                     base_revision, mode, agent_profile, prompt, acceptance_criteria, \
                     pinned_recipe, recipe_digest, workflow_required, workflow_id, review_required \
                     FROM forge_agent.coding_tasks WHERE id = $1",
                    &[&ext_root_task_id, &sibling_id, &idem, &intent_digest],
                )
                .await
                .unwrap();
            admin
                .execute(
                    "INSERT INTO forge_agent.coding_events \
                     (owner_id, project_alias, task_id, sequence, event_kind, payload) \
                     VALUES ($1, 'homelab', $2, 1, 'queued', '{}'::jsonb)",
                    &[&ext_config.owner, &sibling_id],
                )
                .await
                .unwrap();
            admin
                .execute(
                    "INSERT INTO forge_external_workflow.tasks \
                     (owner_id, project_alias, task_id, workflow_id, role) \
                     VALUES ($1, 'homelab', $2, $3, 'author')",
                    &[&ext_config.owner, &sibling_id, &workflow_id],
                )
                .await
                .unwrap();
            siblings.push(sibling_id);
        }

        let external = cluster.connect("fixture_muse").await.unwrap();
        external
            .query_one(
                "SELECT forge_external_agent_api.advertise('homelab', 'muse-db-primary', 'incident-muse-runner')",
                &[],
            )
            .await
            .unwrap();
        (workflow_id, siblings)
    });

    // Case A: release() at generation 1 re-queues the claimed task and emits resumed.
    runtime.block_on(async {
        let external = cluster.connect("fixture_muse").await.unwrap();
        let claim1: Value = external
            .query_one(
                "SELECT forge_external_agent_api.claim('homelab', 'muse-db-primary')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let assignment_id = Uuid::parse_str(claim1["assignment_id"].as_str().unwrap()).unwrap();
        let token1 = Uuid::parse_str(claim1["token"].as_str().unwrap()).unwrap();
        let gen1 = claim1["generation"].as_i64().unwrap() as i32;
        assert_eq!(gen1, 1);

        let release1: Value = external
            .query_one(
                "SELECT forge_external_agent_api.release($1, $2, $3)",
                &[&assignment_id, &gen1, &token1],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(release1["status"], "queued");

        let admin = cluster.connect("postgres").await.unwrap();
        let t_status: String = admin
            .query_one(
                "SELECT status FROM forge_agent.coding_tasks WHERE id = $1",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(t_status, "queued");
        let a_status: String = admin
            .query_one(
                "SELECT status FROM forge_external_agent.assignments WHERE assignment_id = $1",
                &[&assignment_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(a_status, "queued");
        let resumed_count: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_events \
                 WHERE task_id = $1 AND event_kind = 'resumed'",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(resumed_count, 1);
        let cancelled_siblings: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_tasks \
                 WHERE id = ANY($1) AND status <> 'queued'",
                &[&ext_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(cancelled_siblings, 0);

        // Case B: claim/release at generation 2 then generation 3 transitions
        // to 'failed' with actor = {kind: "agent", id: profile}, leaving all 11 siblings queued.
        let claim2: Value = external
            .query_one(
                "SELECT forge_external_agent_api.claim('homelab', 'muse-db-primary')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let token2 = Uuid::parse_str(claim2["token"].as_str().unwrap()).unwrap();
        let gen2 = claim2["generation"].as_i64().unwrap() as i32;
        assert_eq!(gen2, 2);
        let release2: Value = external
            .query_one(
                "SELECT forge_external_agent_api.release($1, $2, $3)",
                &[&assignment_id, &gen2, &token2],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(release2["status"], "queued");

        let claim3: Value = external
            .query_one(
                "SELECT forge_external_agent_api.claim('homelab', 'muse-db-primary')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let token3 = Uuid::parse_str(claim3["token"].as_str().unwrap()).unwrap();
        let gen3 = claim3["generation"].as_i64().unwrap() as i32;
        assert_eq!(gen3, 3);
        let release3: Value = external
            .query_one(
                "SELECT forge_external_agent_api.release($1, $2, $3)",
                &[&assignment_id, &gen3, &token3],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(release3["status"], "failed");

        let t_status: String = admin
            .query_one(
                "SELECT status FROM forge_agent.coding_tasks WHERE id = $1",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(t_status, "failed");
        let a_status: String = admin
            .query_one(
                "SELECT status FROM forge_external_agent.assignments WHERE assignment_id = $1",
                &[&assignment_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(a_status, "failed");
        let failed_payload: Value = admin
            .query_one(
                "SELECT payload FROM forge_agent.coding_events \
                 WHERE task_id = $1 AND event_kind = 'failed' \
                 ORDER BY sequence DESC LIMIT 1",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(failed_payload["actor"]["kind"], "agent");
        assert_eq!(failed_payload["actor"]["id"], "muse-db-primary");

        let still_queued: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_tasks \
                 WHERE id = ANY($1) AND status = 'queued'",
                &[&ext_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(still_queued, 11);
    });

    // Case C1: External coordinator cascade (ExternalWorkflowStore::run_once / cancel_children)
    let ext_store = build_external_store(&ext_config, &ext_pg).unwrap().unwrap();
    assert!(ext_store.run_once().unwrap());

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let wf = admin
            .query_one(
                "SELECT phase, enabled FROM forge_external_workflow.workflows WHERE workflow_id = $1",
                &[&ext_workflow_id],
            )
            .await
            .unwrap();
        assert_eq!(wf.get::<_, String>("phase"), "escalated");
        assert!(!wf.get::<_, bool>("enabled"));

        let failed_status: String = admin
            .query_one(
                "SELECT status FROM forge_agent.coding_tasks WHERE id = $1",
                &[&ext_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(failed_status, "failed");

        let cancelled_siblings: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_tasks \
                 WHERE id = ANY($1) AND status = 'cancelled' AND cancelled_at IS NOT NULL",
                &[&ext_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(cancelled_siblings, 11);

        let cancelled_events: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_events \
                 WHERE task_id = ANY($1) AND event_kind = 'cancelled' \
                 AND payload->>'cause' = 'workflow_cancelled' \
                 AND payload->'actor'->>'kind' = 'coordinator'",
                &[&ext_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(cancelled_events, 11);
    });

    // Case C2: Native coordinator cascade on the SAME cluster
    // (WorkflowStore::claim / recover_tx / escalate_workflow_tasks)
    let mut nat_config = forge_work::work_config::parse_work_config(&json!({
        "owner": "native-incident-fixture",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "codex-author",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1",
        "delivery_enabled": false
    }))
    .unwrap();
    nat_config.delivery_repair_projects.clear();
    nat_config.delivery_repair_authors.clear();

    let nat_pg = pg_for(&cluster, &nat_config.owner, "forge_agent");
    let nat_normal = create_work_service(&nat_config, &nat_pg).unwrap();
    let nat_snapshot = nat_config
        .project_workflow("homelab")
        .unwrap()
        .for_author("codex-author")
        .unwrap()
        .snapshot(
            &nat_config,
            &nat_config.repair_policy,
            &native_policy_matches,
        )
        .unwrap();
    let nat_submit = decode(
        WorkDestination::Submit,
        "i2-nat",
        &json!({
            "kind": "work_submit",
            "request_id": "i2-nat",
            "project_alias": "homelab",
            "base_revision": "a".repeat(40),
            "mode": "plan",
            "agent_profile": "codex-author",
            "prompt": "Native workflow root task",
            "acceptance_criteria": "Pin escalate_workflow_tasks 11-sibling cascade",
            "idempotency_key": "i2-nat-root",
            "workflow_policy_digest": nat_snapshot["policy_digest"],
        }),
    )
    .unwrap();
    let (_, nat_reply) = nat_normal
        .service
        .dispatch(WorkDestination::Submit, "i2-nat", nat_submit, None)
        .unwrap();
    let nat_root_task_id =
        Uuid::parse_str(nat_reply["event"]["task_id"].as_str().unwrap()).unwrap();

    let (nat_workflow_id, nat_sibling_ids) = runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let workflow_id: Uuid = admin
            .query_one(
                "SELECT workflow_id FROM forge_agent.coding_tasks WHERE id = $1",
                &[&nat_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        admin
            .execute(
                "UPDATE forge_agent.coding_tasks \
                 SET status = 'failed', revision = 2, updated_at = clock_timestamp() \
                 WHERE id = $1",
                &[&nat_root_task_id],
            )
            .await
            .unwrap();

        let mut siblings = Vec::with_capacity(11);
        for idx in 0..11 {
            let sibling_id = Uuid::new_v4();
            let idem = format!("i2-nat-sibling-{idx}");
            let intent_digest = forge_work::canonical::sha256_hex(idem.as_bytes());
            admin
                .execute(
                    "INSERT INTO forge_agent.coding_tasks ( \
                     owner_id, project_alias, id, idempotency_key, intent_digest, \
                     base_revision, mode, agent_profile, prompt, acceptance_criteria, \
                     pinned_recipe, recipe_digest, workflow_required, workflow_id, review_required) \
                     SELECT owner_id, project_alias, $2, $3, $4, \
                     base_revision, mode, agent_profile, prompt, acceptance_criteria, \
                     pinned_recipe, recipe_digest, true, $5, review_required \
                     FROM forge_agent.coding_tasks WHERE id = $1",
                    &[
                        &nat_root_task_id,
                        &sibling_id,
                        &idem,
                        &intent_digest,
                        &workflow_id,
                    ],
                )
                .await
                .unwrap();
            admin
                .execute(
                    "INSERT INTO forge_agent.coding_events \
                     (owner_id, project_alias, task_id, sequence, event_kind, payload) \
                     VALUES ($1, 'homelab', $2, 1, 'queued', '{}'::jsonb)",
                    &[&nat_config.owner, &sibling_id],
                )
                .await
                .unwrap();
            siblings.push(sibling_id);
        }
        (workflow_id, siblings)
    });

    let nat_flow = build_workflow_store(&nat_config, &nat_pg).unwrap();
    let _ = nat_flow.claim("native-incident-coordinator").unwrap();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let wf = admin
            .query_one(
                "SELECT phase, enabled, escalation_reason FROM forge_agent.coding_workflows \
                 WHERE workflow_id = $1",
                &[&nat_workflow_id],
            )
            .await
            .unwrap();
        assert_eq!(wf.get::<_, String>("phase"), "escalated");
        assert!(!wf.get::<_, bool>("enabled"));
        assert_eq!(
            wf.get::<_, String>("escalation_reason"),
            "Agent stopped: failed"
        );

        let failed_status: String = admin
            .query_one(
                "SELECT status FROM forge_agent.coding_tasks WHERE id = $1",
                &[&nat_root_task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(failed_status, "failed");

        let cancelled_siblings: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_tasks \
                 WHERE id = ANY($1) AND status = 'cancelled' AND cancelled_at IS NOT NULL",
                &[&nat_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(cancelled_siblings, 11);

        let cancelled_events: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_agent.coding_events \
                 WHERE task_id = ANY($1) AND event_kind = 'cancelled' \
                 AND payload->>'cause' = 'workflow_cancelled' \
                 AND payload->'actor'->>'kind' = 'coordinator'",
                &[&nat_sibling_ids],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(cancelled_events, 11);
    });

    cluster.stop();
}
