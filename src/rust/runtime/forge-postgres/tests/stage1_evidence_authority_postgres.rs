//! Disposable PostgreSQL 16 end-to-end contract tests for Migration 0092
//! authenticated Stage-1 evidence authority (`forge_kernel.principal_session_bindings`,
//! `forge_kernel.stage1_evidence_attestations`, `forge_kernel.append_stage1_evidence`,
//! `forge_kernel.resolve_stage1_evidence`, and direct-SQL `sub_events` bypass guards).

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgKernelStore, PgStage1EvidenceStore};
use forge_work::branch_guardian::feature_merge::{
    EvidenceResolver, EvidenceRule, FeatureMergePolicy, RemotePullRequest,
};
use forge_work::branch_guardian::Revision;
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use forge_work::kernel::{
    frozen_feature_merge_policy_json, ArtifactBlob, KernelError, KernelStoreRequest, LifecycleKind,
    Stage1EvidenceAppendInput, Stage1EvidenceRule, StartOrchestrationCommand, VisibilityBoundary,
    EXCLUDED_SHARED_VERIFIER_DB_ROLES, STAGE1_FEATURE_MERGE_POLICY_KIND, STAGE1_VERIFY_CAPABILITY,
};
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn test_policy() -> FeatureMergePolicy {
    FeatureMergePolicy {
        version: "stage1-1".into(),
        unit_test_run: EvidenceRule {
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
        component_test_report: EvidenceRule {
            suite: "component".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
    }
}

fn report_blob(rule: &EvidenceRule, tree: &str) -> (ArtifactBlob, StageOneArtifactRef) {
    let body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": rule.suite,
        "execution_profile": rule.execution_profile,
        "result": "passed",
        "candidate_tree_sha": tree,
    }))
    .unwrap();
    let blob = ArtifactBlob::from_bytes("application/json", body).unwrap();
    let reference = StageOneArtifactRef {
        locator: format!("stage1/{}/{}", rule.suite, &tree[..8]),
        sha256: blob.sha256.clone(),
    };
    (blob, reference)
}

#[test]
fn pg16_authenticated_stage1_evidence_authority_enforces_bindings_and_rejects_forgery_and_replay() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let policy = test_policy();
    let (policy_digest, policy_spec) = frozen_feature_merge_policy_json(&policy).unwrap();
    let head_oid = "1".repeat(40);
    let tree_sha = "2".repeat(40);
    let corr_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let t0 = 1_797_200_000_000i64;

    // 1. Provision two dedicated non-shared LOGIN NOINHERIT verifier roles:
    //    - `forge_ci_verifier` (entitled under frozen policy)
    //    - `forge_other_verifier` (enrolled + granted ci.verify.execute, but NOT entitled under frozen policy)
    //    Notice: NEITHER verifier role gets any table privileges on orchestrations/sub_events/artifacts/attestations!
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        admin
            .batch_execute(
                "CREATE ROLE forge_ci_verifier LOGIN NOINHERIT;
                 CREATE ROLE forge_other_verifier LOGIN NOINHERIT;
                 GRANT CONNECT ON DATABASE forge_agent TO forge_ci_verifier, forge_other_verifier;
                 GRANT USAGE ON SCHEMA forge_kernel TO forge_ci_verifier, forge_other_verifier;
                 GRANT EXECUTE ON FUNCTION forge_kernel.append_stage1_evidence(
                     uuid, bigint, bigint, uuid, text, text, text, uuid[], text, text, text, text, text, text, text, text, text, bytea, timestamptz
                 ) TO forge_ci_verifier, forge_other_verifier;",
            )
            .await
            .unwrap();

        // Enroll secondary principal + grant + frozen policy + exclusive 1:1 session bindings.
        admin
            .execute(
                "INSERT INTO forge_kernel.principals (principal_id, principal_kind, owner_id, visibility_boundary, active)
                 VALUES ('other-ci-verifier', 'ci', 'mission-control', 'internal', true)
                 ON CONFLICT (principal_id) DO NOTHING",
                &[],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.capability_grants (
                     grant_id, principal_id, owner_id, project_alias, capability, visibility_boundary
                 ) VALUES ($1, 'other-ci-verifier', 'mission-control', 'homelab', $2, 'internal')
                 ON CONFLICT (principal_id, owner_id, project_alias, capability) DO NOTHING",
                &[&Uuid::new_v4(), &STAGE1_VERIFY_CAPABILITY],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO forge_kernel.frozen_policies (policy_digest, policy_kind, spec)
                 VALUES ($1, $2, $3) ON CONFLICT (policy_digest) DO NOTHING",
                &[&policy_digest, &STAGE1_FEATURE_MERGE_POLICY_KIND, &policy_spec],
            )
            .await
            .unwrap();

        // Bind exclusive verifier roles under scoped RLS (proving FORCE RLS WITH CHECK).
        let mut owner_conn = cluster.connect("postgres").await.unwrap();
        let tx = owner_conn.transaction().await.unwrap();
        tx.batch_execute(
            "SET LOCAL ROLE forge_agent_owner;
             SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', true),
                    pg_catalog.set_config('forge.kernel_boundary', 'internal', true);",
        )
        .await
        .unwrap();
        tx.execute(
            "INSERT INTO forge_kernel.principal_session_bindings (db_role, principal_id, owner_id, visibility_boundary, active)
             VALUES
               ('forge_ci_verifier', 'forge-ci-verifier', 'mission-control', 'internal', true),
               ('forge_other_verifier', 'other-ci-verifier', 'mission-control', 'internal', true)",
            &[],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // Prove every shared/non-verifier role is structurally forbidden by CHECK constraint (23514).
        for shared_role in EXCLUDED_SHARED_VERIFIER_DB_ROLES {
            let mut probe = cluster.connect("postgres").await.unwrap();
            let ptx = probe.transaction().await.unwrap();
            ptx.batch_execute(
                "SET LOCAL ROLE forge_agent_owner;
                 SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', true),
                        pg_catalog.set_config('forge.kernel_boundary', 'internal', true);",
            )
            .await
            .unwrap();
            let err = ptx
                .execute(
                    "INSERT INTO forge_kernel.principal_session_bindings (db_role, principal_id, owner_id, visibility_boundary, active)
                     VALUES ($1, 'forge_agent', 'mission-control', 'internal', true)",
                    &[&shared_role],
                )
                .await
                .unwrap_err();
            assert_eq!(
                err.code().map(|c| c.code()),
                Some("23514"),
                "shared role `{shared_role}` must be rejected by principal_session_bindings CHECK constraint: {err}"
            );
            ptx.rollback().await.unwrap();
        }
    });

    // 2. Start orchestration pinned to frozen policy + bind work item.
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let worker_kernel = PgKernelStore::new(worker_cfg.clone(), VisibilityBoundary::Internal);
    worker_kernel
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: corr_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: "mission-control".into(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CiGate,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "stage1_verify".into(),
                initial_queue: Some("ci.stage1".into()),
                policy_digest: Some(policy_digest.clone()),
                overview: json!({"candidate_tree_sha": tree_sha}),
                node_name: "stage1.started".into(),
                actor_id: "forge_coding_worker:codex".into(),
                idempotency_key: "pg16-stage1-start".into(),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "PG16 Stage-1 authority test".into(),
                base_revision: Some(head_oid.clone()),
                metadata: BTreeMap::new(),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    rt.block_on(cluster.admin_exec(
        &[&format!(
            "INSERT INTO forge_kernel.work_items (
                 work_item_id, owner_id, project_alias, correlation_id, title, work_state,
                 owner_agent, candidate_commit_oid, candidate_tree_sha, policy_digest
             ) VALUES (
                 '{work_item_id}', 'mission-control', 'homelab', '{corr_id}', 'Stage 1 auth item',
                 'stage1_verify', 'codex', '{head_oid}', '{tree_sha}', '{policy_digest}'
             )"
        )],
        false,
    ))
    .unwrap();

    let verifier_store = PgStage1EvidenceStore::new(
        PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_ci_verifier".into(),
            ..PgConfig::new("mission-control")
        },
        "homelab",
    );
    let other_verifier_store = PgStage1EvidenceStore::new(
        PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_other_verifier".into(),
            ..PgConfig::new("mission-control")
        },
        "homelab",
    );
    let worker_stage1 = PgStage1EvidenceStore::new(worker_cfg, "homelab");
    let guardian_store = PgStage1EvidenceStore::new(
        PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("mission-control")
        },
        "homelab",
    );

    let (unit_blob, unit_ref) = report_blob(&policy.unit_test_run, &tree_sha);
    let (comp_blob, comp_ref) = report_blob(&policy.component_test_report, &tree_sha);

    let mk_input = |version: i64,
                    seq: i64,
                    sub_id: Uuid,
                    idem: &str,
                    rule: Stage1EvidenceRule,
                    claimed: Option<&str>,
                    blob: &ArtifactBlob,
                    locator: &str| {
        let suite = match rule {
            Stage1EvidenceRule::UnitTestRun => "unit",
            Stage1EvidenceRule::ComponentTestReport => "component",
        };
        Stage1EvidenceAppendInput {
            correlation_id: corr_id,
            expected_version: version,
            expected_last_seq: seq,
            sub_event_id: sub_id,
            node_name: format!("stage1.{suite}"),
            claimed_actor_id: claimed.map(str::to_string),
            idempotency_key: idem.into(),
            causation_ids: Vec::new(),
            stage: "stage1_verify".into(),
            locator: locator.into(),
            evidence_rule: rule,
            suite: suite.into(),
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: tree_sha.clone(),
            artifact: blob.clone(),
            now_unix_ms: t0 + 1_000,
        }
    };

    // 3. Denials BEFORE any valid append — assert ZERO partial state!
    // (a) Forged actor_id from entitled verifier role.
    assert!(matches!(
        verifier_store.append_evidence(&mk_input(
            1,
            1,
            Uuid::new_v4(),
            "pg16-forged-actor",
            Stage1EvidenceRule::UnitTestRun,
            Some("other-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));
    // (b) Shared DB roles (forge_coding_worker & forge_coding_reconciler) attempting append_stage1_evidence.
    assert!(matches!(
        worker_stage1.append_evidence(&mk_input(
            1,
            1,
            Uuid::new_v4(),
            "pg16-worker-attempt",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));
    assert!(matches!(
        guardian_store.append_evidence(&mk_input(
            1,
            1,
            Uuid::new_v4(),
            "pg16-guardian-attempt",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));
    // (c) Unentitled dedicated verifier (enrolled + granted ci.verify.execute, but NOT in frozen policy).
    assert!(matches!(
        other_verifier_store.append_evidence(&mk_input(
            1,
            1,
            Uuid::new_v4(),
            "pg16-unentitled",
            Stage1EvidenceRule::UnitTestRun,
            Some("other-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));
    // (d) Direct SQL sub_events forgery by forge_coding_worker (both stage1.evidence and reserved actor_id).
    rt.block_on(async {
        let mut worker_conn = cluster.connect("forge_coding_worker").await.unwrap();
        for (node_kind, actor_id) in [
            ("stage1.evidence", "forge-ci-verifier"),
            ("stage1.evidence", "forge_coding_worker:codex"),
            ("stage.blocked", "forge-ci-verifier"),
        ] {
            let tx = worker_conn.transaction().await.unwrap();
            tx.batch_execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', true),
                        pg_catalog.set_config('forge.kernel_boundary', 'internal', true);",
            )
            .await
            .unwrap();
            let err = tx
                .execute(
                    "INSERT INTO forge_kernel.sub_events (
                         correlation_id, seq, sub_event_id, node_role, node_kind, node_name,
                         actor_id, idempotency_key, causation_ids, artifact_sha256, payload
                     ) VALUES (
                         $1, 2, $2, 'stage', $3, 'spoof.node', $4, $5, '{}'::uuid[], NULL, '{}'::jsonb
                     )",
                    &[
                        &corr_id,
                        &Uuid::new_v4(),
                        &node_kind,
                        &actor_id,
                        &format!("spoof-{node_kind}-{actor_id}"),
                    ],
                )
                .await
                .unwrap_err();
            assert_eq!(
                err.code().map(|c| c.code()),
                Some("42501"),
                "direct SQL sub_events insert ({node_kind}, {actor_id}) must fail with 42501: {err}"
            );
            tx.rollback().await.unwrap();
        }

        // Confirm ZERO partial state in PostgreSQL after every denial!
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT o.version, o.last_seq,
                        (SELECT count(*) FROM forge_kernel.sub_events se WHERE se.correlation_id = $1),
                        (SELECT count(*) FROM forge_kernel.stage1_evidence_attestations a WHERE a.correlation_id = $1),
                        (SELECT count(*) FROM forge_kernel.artifacts art WHERE art.sha256 = $2)
                   FROM forge_kernel.orchestrations o
                  WHERE o.correlation_id = $1",
                &[&corr_id, &unit_blob.sha256],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 1, "version must remain 1");
        assert_eq!(row.get::<_, i64>(1), 1, "last_seq must remain 1");
        assert_eq!(row.get::<_, i64>(2), 1, "only start sub_event may exist");
        assert_eq!(row.get::<_, i64>(3), 0, "zero attestations may exist");
        assert_eq!(row.get::<_, i64>(4), 0, "zero artifacts may exist");
    });

    // 4. Entitled verifier appends both unit_test_run (claimed_actor_id = None -> derived from session_user!)
    //    and component_test_report (claimed_actor_id = Some("forge-ci-verifier")).
    let unit_sub_id = Uuid::new_v4();
    let unit_rcpt = verifier_store
        .append_evidence(&mk_input(
            1,
            1,
            unit_sub_id,
            "pg16-unit-ok",
            Stage1EvidenceRule::UnitTestRun,
            None,
            &unit_blob,
            &unit_ref.locator,
        ))
        .unwrap();
    assert_eq!(unit_rcpt.version, 2);
    assert_eq!(unit_rcpt.seq, 2);
    assert_eq!(unit_rcpt.authenticated_principal, "forge-ci-verifier");
    assert_eq!(unit_rcpt.authenticated_db_role, "forge_ci_verifier");
    assert_eq!(unit_rcpt.policy_digest, policy_digest);

    let comp_sub_id = Uuid::new_v4();
    let comp_rcpt = verifier_store
        .append_evidence(&mk_input(
            2,
            2,
            comp_sub_id,
            "pg16-comp-ok",
            Stage1EvidenceRule::ComponentTestReport,
            Some("forge-ci-verifier"),
            &comp_blob,
            &comp_ref.locator,
        ))
        .unwrap();
    assert_eq!(comp_rcpt.version, 3);
    assert_eq!(comp_rcpt.seq, 3);
    assert_eq!(comp_rcpt.authenticated_principal, "forge-ci-verifier");

    // 5. Replayed sub-events (sub_event_id, idempotency_key, locator+sha256) each fail with Conflict
    //    and persist ZERO partial state!
    assert!(matches!(
        verifier_store.append_evidence(&mk_input(
            3,
            3,
            unit_sub_id,
            "pg16-replay-fresh-idem",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            "stage1/unit/fresh-loc",
        )),
        Err(KernelError::Conflict(_))
    ));
    assert!(matches!(
        verifier_store.append_evidence(&mk_input(
            3,
            3,
            Uuid::new_v4(),
            "pg16-unit-ok",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            "stage1/unit/fresh-loc-2",
        )),
        Err(KernelError::Conflict(_))
    ));
    assert!(matches!(
        verifier_store.append_evidence(&mk_input(
            3,
            3,
            Uuid::new_v4(),
            "pg16-replay-fresh-idem-3",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Conflict(_))
    ));

    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let row = admin
            .query_one(
                "SELECT o.version, o.last_seq,
                        (SELECT count(*) FROM forge_kernel.sub_events se WHERE se.correlation_id = $1),
                        (SELECT count(*) FROM forge_kernel.stage1_evidence_attestations a WHERE a.correlation_id = $1)
                   FROM forge_kernel.orchestrations o
                  WHERE o.correlation_id = $1",
                &[&corr_id],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 3);
        assert_eq!(row.get::<_, i64>(1), 3);
        assert_eq!(row.get::<_, i64>(2), 3);
        assert_eq!(row.get::<_, i64>(3), 2);
    });

    // 6. Guardian (connecting as forge_coding_reconciler) resolves both artifacts via
    //    PgStage1EvidenceStore as EvidenceResolver + frozen policy and FeatureMergePolicy::check ACCEPTS!
    let loaded_policy = guardian_store
        .load_frozen_feature_merge_policy(&policy_digest)
        .unwrap()
        .expect("frozen policy");
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: head_oid.clone(),
        },
        work_item_id,
        pr_number: 101,
        candidate_tree_sha: tree_sha.clone(),
        unit_test_run: unit_ref.clone(),
        component_test_report: comp_ref.clone(),
    };
    let remote = RemotePullRequest {
        number: 101,
        head_branch: "feature/codex".into(),
        base_branch: "main".into(),
        head: Revision {
            oid: head_oid,
            tree: tree_sha.clone(),
        },
    };
    let resolved_unit = guardian_store.resolve(&ready, &unit_ref).unwrap();
    let resolved_comp = guardian_store.resolve(&ready, &comp_ref).unwrap();
    assert_eq!(
        resolved_unit.as_ref().unwrap().authenticated_verifier,
        "forge-ci-verifier"
    );
    assert_eq!(
        resolved_comp.as_ref().unwrap().authenticated_verifier,
        "forge-ci-verifier"
    );
    let checked = loaded_policy
        .check(
            &ready,
            &remote,
            resolved_unit.as_ref(),
            resolved_comp.as_ref(),
        )
        .unwrap();
    assert_eq!(checked.pr_number(), 101);

    // 7. Verify append-only immutability and FORCE ROW LEVEL SECURITY even for forge_agent_owner.
    rt.block_on(async {
        let mut owner_conn = cluster.connect("postgres").await.unwrap();
        // Without RLS GUCs, FORCE RLS hides all rows even from forge_agent_owner.
        let tx = owner_conn.transaction().await.unwrap();
        tx.batch_execute("SET LOCAL ROLE forge_agent_owner;")
            .await
            .unwrap();
        let hidden_bindings: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.principal_session_bindings",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let hidden_attestations: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.stage1_evidence_attestations",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            hidden_bindings, 0,
            "FORCE RLS must hide bindings without GUCs"
        );
        assert_eq!(
            hidden_attestations, 0,
            "FORCE RLS must hide attestations without GUCs"
        );
        tx.rollback().await.unwrap();

        // Append-only mutation trigger rejects UPDATE and DELETE on stage1_evidence_attestations.
        let tx = owner_conn.transaction().await.unwrap();
        tx.batch_execute(
            "SET LOCAL ROLE forge_agent_owner;
             SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', true),
                    pg_catalog.set_config('forge.kernel_boundary', 'internal', true);",
        )
        .await
        .unwrap();
        let upd_err = tx
            .execute(
                "UPDATE forge_kernel.stage1_evidence_attestations SET locator = 'tampered'",
                &[],
            )
            .await
            .unwrap_err();
        assert_eq!(upd_err.code().map(|c| c.code()), Some("42501"));
        tx.rollback().await.unwrap();
    });
}
