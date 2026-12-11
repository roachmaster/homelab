//! PostgreSQL 16 integration tests for defect round 2 Items A & C
//! (authoritative task-pinned visibility classification and anti-promotion boundary protection).

#![cfg(feature = "test-support")]

use chrono::{SecondsFormat, Utc};
use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::publication_store_adapter::PgPublicationStore;
use forge_postgres::runner_composition::create_work_service;
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::canonical::sha256_hex;
use forge_work::kernel::{
    KernelStoreRequest, KernelStoreResponse, OrchestrationStatus, VisibilityBoundary,
};
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_api::{decode, WorkDestination};
use forge_work::work_config::parse_work_config;
use serde_json::json;
use uuid::Uuid;

#[test]
fn round2_item_a_contrary_internal_alias_cannot_suppress_pinned_external_classification_on_pg16() {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    // Today's catalog maps `codex-author` to INTERNAL settings.
    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }
    }))
    .unwrap();

    let agent_pg = PgConfig {
        host: host.clone(),
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let reconciler_pg = PgConfig {
        host,
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new(owner)
    };
    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let external_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::External);

    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let digest = "b".repeat(64);
    let ext_recipe = json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-external-db-v2",
        "mode": "implement",
        "generation_token_limit": null,
        "policy_digest": digest
    });
    let ext_attempt_recipe = json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-coding-v10",
        "mode": "implement",
        "generation_token_limit": null,
        "policy_digest": digest
    });
    let task_first_insert = Uuid::new_v4();
    let task_misseeded = Uuid::new_v4();
    let misseeded_review = Uuid::new_v4();
    let task_review_first = Uuid::new_v4();
    let attempt_review_first = Uuid::new_v4();
    let attempt_unit_name = format!("forge-coding-{}", attempt_review_first.simple());
    let attempt_stop_proof = json!({
        "unit_name": attempt_unit_name,
        "scope_stopped": true,
        "source": "systemd",
        "checked_at": Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
    });
    let receipt_review_first = Uuid::new_v4();
    let review_first_id = Uuid::new_v4();

    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        // 1. First-insert with contrary internal alias (`codex-author`), pinned external recipe.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-first-insert', $3, $4, 'implement', \
                           'codex-author', 'Historically external', 'Visible externally', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_first_insert, &digest, &base_rev, &ext_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_events ( \
                    owner_id, project_alias, task_id, sequence, event_kind, payload \
                 ) VALUES ($1, 'homelab', $2, 1, 'queued', '{\"revision\":1,\"status\":\"queued\"}'::jsonb)",
                &[&owner, &task_first_insert],
            )
            .await
            .unwrap();

        // 2. Mis-seeded head (internal, seeded=true) + child review, final touch is Cancel with contrary internal alias.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-misseeded', $3, $4, 'implement', \
                           'codex-author', 'Historically external misseeded', 'Visible externally', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_misseeded, &digest, &base_rev, &ext_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_events ( \
                    owner_id, project_alias, task_id, sequence, event_kind, payload \
                 ) VALUES ($1, 'homelab', $2, 1, 'queued', '{\"revision\":1,\"status\":\"queued\"}'::jsonb)",
                &[&owner, &task_misseeded],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, owner_id, project_alias, lifecycle_kind, visibility_boundary, \
                    current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, 'homelab', 'coding_task', 'internal', 'implement', 'queued', \
                           'coding.codex-author', 1, 1, '{\"seeded\": true}'::jsonb)",
                &[&task_misseeded, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'coding.seeded', 'system', \
                           'seed_start_r2a', '{\"kind\":\"lifecycle.started\",\"title\":\"Seeded\",\"metadata\":{}}'::jsonb)",
                &[&task_misseeded, &Uuid::new_v4()],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, parent_correlation_id, owner_id, project_alias, lifecycle_kind, \
                    visibility_boundary, current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, $3, 'homelab', 'peer_review', 'internal', 'local', 'queued', \
                           'review.verify', 1, 1, '{}'::jsonb)",
                &[&misseeded_review, &task_misseeded, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'review.queued', 'system', \
                           'seed_rev_r2a', '{\"kind\":\"lifecycle.started\",\"title\":\"Review\",\"metadata\":{}}'::jsonb)",
                &[&misseeded_review, &Uuid::new_v4()],
            )
            .await
            .unwrap();

        // 3. Review-claim first touch on historical external task with contrary alias.
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required, latest_attempt_id \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2a-rev-first', $3, $4, 'implement', \
                           'codex-author', 'Historically external review', 'Visible externally', \
                           $5, $3, 'awaiting_review', 2, true, $6)",
                &[
                    &owner,
                    &task_review_first,
                    &digest,
                    &base_rev,
                    &ext_recipe,
                    &attempt_review_first,
                ],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_attempts ( \
                    owner_id, project_alias, task_id, attempt_id, attempt_no, attempt_token, \
                    agent_profile, pinned_recipe, recipe_digest, worker_role, worker_id, \
                    worker_incarnation, unit_name, phase, reservation_active, lease_expires_at, \
                    deadline_at, outcome, outcome_digest, publish_receipt, published_at, \
                    result_sha256, result_byte_count, result_chunk_count \
                 ) VALUES ($1, 'homelab', $2, $3, 1, $4, 'codex-author', $5, $6, \
                           'forge_coding_worker', 'ext-w2', $4, $7, 'stopped', \
                           false, NULL, clock_timestamp() + interval '1 hour', \
                           'awaiting_review', $6, '{}'::jsonb, clock_timestamp(), $6, 32, 1)",
                &[
                    &owner,
                    &task_review_first,
                    &attempt_review_first,
                    &Uuid::new_v4(),
                    &ext_attempt_recipe,
                    &digest,
                    &attempt_unit_name,
                ],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reconciliation_receipts ( \
                    receipt_id, owner_id, project_alias, task_id, attempt_id, task_revision, \
                    workspace_digest, stop_proof \
                 ) VALUES ($1, $2, 'homelab', $3, $4, 2, $5, $6)",
                &[
                    &receipt_review_first,
                    &owner,
                    &task_review_first,
                    &attempt_review_first,
                    &digest,
                    &attempt_stop_proof,
                ],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_reviews ( \
                    review_id, owner_id, project_alias, task_id, attempt_id, \
                    reconciliation_receipt_id, base_revision, workspace_digest, \
                    parent_result_sha256, source_revision, review_no, round, status \
                 ) VALUES ($1, $2, 'homelab', $3, $4, $5, $6, $7, $7, 2, 1, 0, 'pending')",
                &[
                    &review_first_id,
                    &owner,
                    &task_review_first,
                    &attempt_review_first,
                    &receipt_review_first,
                    &base_rev,
                    &digest,
                ],
            )
            .await
            .unwrap();
    });

    // Execute Cancel for cases 1 & 2, and review_claim for case 3.
    for (req_id, tid, idem) in [
        ("req-r2a-1", task_first_insert, "r2a-cancel-first"),
        ("req-r2a-2", task_misseeded, "r2a-cancel-misseeded"),
    ] {
        let cmd = decode(
            WorkDestination::Cancel,
            req_id,
            &json!({
                "kind": "work_cancel",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": tid.to_string(),
                "expected_revision": 1,
                "idempotency_key": idem,
            }),
        )
        .unwrap();
        runner
            .service
            .dispatch(WorkDestination::Cancel, req_id, cmd, None)
            .unwrap();
    }
    let pub_store = PgPublicationStore::new(reconciler_pg);
    let claimed = pub_store
        .review_claim("reconciler-r2a")
        .unwrap()
        .expect("review_claim must claim pre-Slice-2 external review");
    assert_eq!(
        claimed["review_id"].as_str(),
        Some(review_first_id.to_string().as_str())
    );

    // All three tasks and their child reviews MUST be visible to external_reader!
    for id in [
        task_first_insert,
        task_misseeded,
        misseeded_review,
        task_review_first,
        review_first_id,
    ] {
        let KernelStoreResponse::Timeline { head, .. } = external_reader
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id: id,
                after_seq: 0,
            })
            .unwrap_or_else(|e| panic!("external reader must observe `{id}`: {e:?}"))
        else {
            panic!("expected Timeline for `{id}`");
        };
        assert_eq!(head.visibility_boundary, VisibilityBoundary::External);
    }
}

#[test]
fn round2_item_c_cancel_with_external_alias_keeps_internal_head_and_artifacts_invisible_externally_on_pg16(
) {
    if !pg16_available() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cluster = DisposablePostgresCluster::start().unwrap();
    let owner = "mission-control";
    let host = cluster.root.to_string_lossy().into_owned();

    // Today's catalog configures `muse-db-primary` as EXTERNAL.
    let work_cfg = parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        }
    }))
    .unwrap();

    let agent_pg = PgConfig {
        host,
        user: "forge_agent".into(),
        ..PgConfig::new(owner)
    };
    let runner = create_work_service(&work_cfg, &agent_pg).unwrap();
    let internal_reader = PgKernelStore::new(agent_pg.clone(), VisibilityBoundary::Internal);
    let external_reader = PgKernelStore::new(agent_pg, VisibilityBoundary::External);

    let base_rev = "c885d26dcf16cf59aa7bf14229971d537f5a09c9";
    let digest = "c".repeat(64);
    let int_recipe = json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": "implement",
        "generation_token_limit": null,
        "policy_digest": digest
    });
    let task_id = Uuid::new_v4();
    let secret_body = b"internal secret artifact bytes".to_vec();
    let secret_sha = sha256_hex(&secret_body);

    // Seed a historically INTERNAL task + internal kernel head + internal artifact,
    // whose agent_profile alias (`muse-db-primary`) is now External in today's catalog.
    runtime.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_tasks ( \
                    owner_id, project_alias, id, correlation_id, idempotency_key, intent_digest, \
                    base_revision, mode, agent_profile, prompt, acceptance_criteria, pinned_recipe, \
                    recipe_digest, status, revision, review_required \
                 ) VALUES ($1, 'homelab', $2, $2, 'r2c-int-task', $3, $4, 'implement', \
                           'muse-db-primary', 'Internal secret prompt', 'Stay internal', \
                           $5, $3, 'queued', 1, true)",
                &[&owner, &task_id, &digest, &base_rev, &int_recipe],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_agent.coding_events ( \
                    owner_id, project_alias, task_id, sequence, event_kind, payload \
                 ) VALUES ($1, 'homelab', $2, 1, 'queued', '{\"revision\":1,\"status\":\"queued\"}'::jsonb)",
                &[&owner, &task_id],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
                 VALUES ($1, 'text/plain', $2, $3)",
                &[&secret_sha, &(secret_body.len() as i32), &secret_body],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.orchestrations ( \
                    correlation_id, owner_id, project_alias, lifecycle_kind, visibility_boundary, \
                    current_stage, status, assigned_queue, version, last_seq, overview \
                 ) VALUES ($1, $2, 'homelab', 'coding_task', 'internal', 'implement', 'queued', \
                           'coding.muse-db-primary', 1, 1, '{\"seeded\": true}'::jsonb)",
                &[&task_id, &owner],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.sub_events ( \
                    correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
                    idempotency_key, artifact_sha256, payload \
                 ) VALUES ($1, 1, $2, 'starting', 'lifecycle.started', 'coding.admitted', 'operator', \
                           'r2c-start-int', $3, '{\"kind\":\"lifecycle.started\",\"title\":\"Internal\",\"metadata\":{}}'::jsonb)",
                &[&task_id, &Uuid::new_v4(), &secret_sha],
            )
            .await
            .unwrap();
    });

    // Cancel arrives carrying today's External catalog alias `muse-db-primary`.
    let cancel_cmd = decode(
        WorkDestination::Cancel,
        "req-r2c-cancel",
        &json!({
            "kind": "work_cancel",
            "request_id": "req-r2c-cancel",
            "project_alias": "homelab",
            "task_id": task_id.to_string(),
            "expected_revision": 1,
            "idempotency_key": "r2c-cancel-1",
        }),
    )
    .unwrap();
    runner
        .service
        .dispatch(WorkDestination::Cancel, "req-r2c-cancel", cancel_cmd, None)
        .unwrap();

    // Head stays internal and cancelled; external reader MUST NOT observe timeline or artifact!
    let KernelStoreResponse::Timeline { head, .. } = internal_reader
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected internal Timeline");
    };
    assert_eq!(head.visibility_boundary, VisibilityBoundary::Internal);
    assert_eq!(head.status, OrchestrationStatus::Cancelled);

    assert!(
        external_reader
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id: task_id,
                after_seq: 0,
            })
            .is_err(),
        "Item C: external reader must NOT see cancelled historically internal task"
    );
    assert_eq!(
        external_reader
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: secret_sha,
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(None),
        "Item C: internal artifact must remain invisible externally after cancel with External alias"
    );
}
