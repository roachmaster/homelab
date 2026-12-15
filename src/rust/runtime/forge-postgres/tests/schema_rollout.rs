//! Protected-main migration checks against the standard socket-only PostgreSQL 16 fixture,
//! plus offline M0090 SDLC/FEBOK and M0091 WorkState queue rollout contract & fail-first guards.
#![cfg(feature = "test-support")]
use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, sql_dir, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgWorkQueueStore};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    empty_metadata, AdvanceStageInput, BacklogEnqueueInput, BlockKind, ClaimWorkInput,
    ClaimWorkspaceOrderBindingInput, IntakeKind, OpenBlockDecisionInput, PacketSettleIntakeInput,
    PacketSliceSpec, RecordStageFactInput, ResolveBlockDecisionInput, StageFact, TerminalOutcome,
    TerminalSettleInput, WorkItemKind, WorkQueueError, WorkQueueRequest, WorkQueueResponse,
    WorkState,
};
use std::collections::BTreeSet;
use std::sync::Barrier;

const EXPECTED_WORK_STATES: [&str; 7] = [
    "queued",
    "in_progress",
    "stage1_verify",
    "stage2_main",
    "stage3_rc",
    "stage4_qa",
    "done",
];

const EXPECTED_STAGE_FACTS: [&str; 5] = [
    "merged",
    "main_embedded_passed",
    "rc_passed",
    "deployed",
    "qa_passed",
];

const EXPECTED_BLOCK_KINDS: [&str; 3] = ["unmet_dependency", "stage_failure", "authorization_gate"];

const EXPECTED_DEFECT_TAXONOMY_CODES: [&str; 23] = [
    "REQ-01", "REQ-02", "REQ-03", "REQ-04", "REQ-05", "CMP-01", "CMP-02", "CMP-03", "PLN-01",
    "PLN-02", "IMP-01", "IMP-02", "IMP-03", "TST-01", "TST-02", "TST-03", "TST-04", "INT-01",
    "CFG-01", "ENV-01", "GOV-01", "GOV-02", "GOV-03",
];

const M0090_BASE_TABLES: [&str; 8] = [
    "work_items",
    "stage_facts",
    "transition_block_decisions",
    "work_dependencies",
    "defect_taxonomy",
    "defect_rcas",
    "requirement_contracts",
    "comprehension_manifests",
];

const M0090_VIEWS: [&str; 6] = [
    "work_dependency_satisfaction_v",
    "dora_metrics_v",
    "toc_wip_aging_v",
    "toc_authorization_gate_dwell_v",
    "toc_authorization_gate_summary_v",
    "defect_escape_distribution_v",
];

const M0090_FUNCTIONS: [&str; 3] = [
    "_reject_stage_facts_mutation()",
    "_reject_work_dependency_cycle()",
    "_validate_defect_rca_codes()",
];

#[test]
fn preflight_rolls_back_and_concurrent_migration_runners_share_one_committed_history() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start_provisioned().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let visible = || {
        rt.block_on(async {
            peer.query_one(
                "SELECT to_regclass('forge_agent.schema_migrations') IS NOT NULL",
                &[],
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        })
    };
    assert!(!visible());
    rt.block_on(peer.batch_execute("BEGIN; SELECT pg_catalog.pg_advisory_xact_lock(20261111,1)"))
        .unwrap();
    let error = cluster.preflight_migrations().unwrap_err();
    assert!(error.contains("lock timeout"), "{error}");
    assert!(!visible());
    rt.block_on(peer.batch_execute("ROLLBACK")).unwrap();

    cluster.preflight_migrations().unwrap();
    assert!(!visible(), "preflight committed its migration ledger");
    let barrier = Barrier::new(2);
    std::thread::scope(|s| {
        let apply = || {
            barrier.wait();
            cluster.apply_and_verify().unwrap();
        };
        let a = s.spawn(apply);
        let b = s.spawn(apply);
        a.join().unwrap();
        b.join().unwrap();
    });
    assert!(visible());
    rt.block_on(async {
        let row = peer
            .query_one(
                "SELECT count(*),count(DISTINCT version),bool_or(version=55),max(version), \
                    bool_or(version=83 AND name='fsm_event_kernel'), \
                    bool_or(version=84 AND name='fsm_kernel_outbox_boundary_rls'), \
                    bool_or(version=85 AND name='fsm_kernel_artifact_boundary_rls'), \
                    bool_or(version=86 AND name='fsm_kernel_sub_events_artifact_entitlement'), \
                    bool_or(version=87 AND name='branch_guardian_and_defects'), \
                    bool_or(version=88 AND name='workspace_publish_authority'), \
                    bool_or(version=89 AND name='workspace_publish_candidate_binding'), \
                    bool_or(version=90 AND name='sdlc_febok_kernel'), \
                    bool_or(version=91 AND name='work_queue_claiming'), \
                    bool_or(version=92 AND name='stage1_evidence_authority'), \
                    bool_or(version=94 AND name='claim_workspace_order_binding'), \
                    bool_or(version=96 AND name='stage_scoped_policy_binding'), \
                    bool_or(version=97 AND name='workspace_claim_reservation'), \
                    bool_or(version=98 AND name='atomic_workspace_claim'), \
                    bool_or(version=99 AND name='workspace_stage1_evidence_observer') \
             FROM forge_agent.schema_migrations",
                &[],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(16));
        assert!(row.get::<_, bool>(17));
        assert!(row.get::<_, bool>(18));
        assert_eq!(row.get::<_, i64>(0), row.get::<_, i64>(1));
        assert!(!row.get::<_, bool>(2), "separately gated proxy cutover ran");
        assert_eq!(row.get::<_, i32>(3), 99);
        assert!(
            row.get::<_, bool>(4),
            "migration 0083 (fsm_event_kernel) must be recorded"
        );
        assert!(
            row.get::<_, bool>(5),
            "migration 0084 (fsm_kernel_outbox_boundary_rls) must be recorded"
        );
        assert!(
            row.get::<_, bool>(6),
            "migration 0085 (fsm_kernel_artifact_boundary_rls) must be recorded"
        );
        assert!(
            row.get::<_, bool>(7),
            "migration 0086 (fsm_kernel_sub_events_artifact_entitlement) must be recorded"
        );
        assert!(
            row.get::<_, bool>(8),
            "migration 0087 (branch_guardian_and_defects) must be recorded"
        );
        assert!(
            row.get::<_, bool>(9),
            "migration 0088 (workspace_publish_authority) must be recorded"
        );
        assert!(
            row.get::<_, bool>(10),
            "migration 0089 (workspace_publish_candidate_binding) must be recorded"
        );
        assert!(
            row.get::<_, bool>(11),
            "migration 0090 (sdlc_febok_kernel) must be recorded"
        );
        assert!(
            row.get::<_, bool>(12),
            "migration 0091 (work_queue_claiming) must be recorded"
        );
        assert!(
            row.get::<_, bool>(13),
            "migration 0092 (stage1_evidence_authority) must be recorded"
        );
        assert!(
            row.get::<_, bool>(14),
            "migration 0094 (claim_workspace_order_binding) must be recorded"
        );
        assert!(
            row.get::<_, bool>(15),
            "migration 0096 (stage_scoped_policy_binding) must be recorded"
        );
        let policies = peer
            .query(
                "SELECT c.relname::text, c.relrowsecurity, c.relforcerowsecurity, \
                        p.polqual IS NOT NULL, p.polwithcheck IS NOT NULL \
                 FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid \
                 WHERE p.polrelid IN ( \
                     'forge_kernel.branch_anchors'::regclass, \
                     'forge_kernel.branch_defects'::regclass, \
                     'forge_kernel.workspace_publish_receipts'::regclass, \
                     'forge_kernel.work_items'::regclass, \
                     'forge_kernel.stage_facts'::regclass, \
                     'forge_kernel.transition_block_decisions'::regclass, \
                     'forge_kernel.work_dependencies'::regclass, \
                     'forge_kernel.defect_taxonomy'::regclass, \
                     'forge_kernel.defect_rcas'::regclass, \
                     'forge_kernel.requirement_contracts'::regclass, \
                     'forge_kernel.comprehension_manifests'::regclass, \
                     'forge_kernel.project_claim_sequences'::regclass, \
                     'forge_kernel.principal_session_bindings'::regclass, \
                     'forge_kernel.stage1_evidence_tx_proofs'::regclass, \
                     'forge_kernel.stage1_evidence_attestations'::regclass, \
                     'forge_kernel.work_claim_workspace_bindings'::regclass \
                 ) \
                 ORDER BY c.relname",
                &[],
            )
            .await
            .unwrap();
        let names: Vec<String> = policies
            .iter()
            .map(|policy| {
                let name: String = policy.get(0);
                assert!(policy.get::<_, bool>(1));
                if matches!(
                    name.as_str(),
                    "project_claim_sequences"
                        | "principal_session_bindings"
                        | "stage1_evidence_tx_proofs"
                        | "stage1_evidence_attestations"
                        | "work_claim_workspace_bindings"
                ) {
                    assert!(
                        policy.get::<_, bool>(2),
                        "{name} must FORCE ROW LEVEL SECURITY"
                    );
                }
                assert!(policy.get::<_, bool>(3));
                assert!(policy.get::<_, bool>(4));
                name
            })
            .collect();
        assert_eq!(
            names,
            [
                "branch_anchors",
                "branch_defects",
                "comprehension_manifests",
                "defect_rcas",
                "defect_taxonomy",
                "principal_session_bindings",
                "project_claim_sequences",
                "requirement_contracts",
                "stage1_evidence_attestations",
                "stage1_evidence_tx_proofs",
                "stage_facts",
                "transition_block_decisions",
                "work_claim_workspace_bindings",
                "work_dependencies",
                "work_items",
                "workspace_publish_receipts",
            ]
        );
    });
}

#[test]
fn migration_0082_drops_stale_tables_from_scratch_and_idempotently() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let (version_82, surviving_count): (bool, i64) = rt.block_on(async {
        let row = peer
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version = 82 AND name = 'drop_stale_tables'), \
                 (SELECT count(*) FROM information_schema.tables WHERE table_schema = 'forge_agent' AND table_type = 'BASE TABLE')",
                &[],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    });
    assert!(version_82, "migration 0082 must be recorded");
    assert_eq!(
        surviving_count, 67,
        "fresh full migration chain must leave the 67 surviving forge_agent base tables"
    );

    // Re-executing migration 0082 directly when the 11 tables and 3 FKs are
    // already absent must succeed cleanly (IF EXISTS semantics) without altering
    // the surviving table set.
    let migration_sql =
        std::fs::read_to_string(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../../resources/deploy/mission-control/sql/migrations/0082_drop_stale_tables.sql",
        ))
        .unwrap();
    rt.block_on(async {
        peer.batch_execute(&format!(
            "BEGIN; SET LOCAL ROLE forge_agent_owner; {migration_sql} COMMIT;"
        ))
        .await
        .unwrap();
        let after_count: i64 = peer
            .query_one(
                "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'forge_agent' AND table_type = 'BASE TABLE'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(after_count, surviving_count);
    });
}

fn run_cluster_psql(cluster: &DisposablePostgresCluster, user: &str, extra_args: &[String]) {
    let client =
        forge_clients::process::SystemProcessClient::new(forge_clients::process::Config::default());
    let mut args = vec![
        "-h".to_string(),
        cluster.root.to_string_lossy().into_owned(),
        "-U".to_string(),
        user.to_string(),
        "-X".to_string(),
        "-v".to_string(),
        "ON_ERROR_STOP=1".to_string(),
    ];
    args.extend_from_slice(extra_args);
    forge_postgres::pg_fixture::run_with(&client, "psql", &args, 40).unwrap();
}

#[test]
fn live_m59_with_muse_events_and_m55_upgrades_cleanly_through_head_and_verifies() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start_provisioned().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let sql_dir = forge_postgres::pg_fixture::sql_dir();

    // 1. Seed the exact Dec 1 live topology: migrations 0001..0059 + optional
    //    reader logins (`muse_events` with future-table SELECT default ACL,
    //    `homelab_mcp` with reviewed direct read) + M55 pg_proxy cutover.
    let apply_raw = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let m60_marker =
        "SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=60)";
    let m59_prefix = apply_raw
        .split_once(m60_marker)
        .expect("migration 60 marker in apply.sql")
        .0;
    let abs_mig = format!("\\i {}/migrations/", sql_dir.display());
    let apply_m59 = format!(
        "{}\nCOMMIT;\n",
        m59_prefix.replace("\\ir migrations/", &abs_mig)
    );
    let apply_m59_path = cluster.root.join("apply-up-to-m59.sql");
    std::fs::write(&apply_m59_path, apply_m59).unwrap();

    rt.block_on(async {
        peer.batch_execute(
            "CREATE ROLE muse_events LOGIN NOINHERIT; \
             CREATE ROLE homelab_mcp LOGIN NOINHERIT;",
        )
        .await
        .unwrap();
    });

    run_cluster_psql(
        &cluster,
        "postgres",
        &[
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            apply_m59_path.to_string_lossy().into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-muse-read-access.sql")
                .to_string_lossy()
                .into_owned(),
        ],
    );
    cluster.apply_cutover().unwrap();
    rt.block_on(async {
        peer.batch_execute(
            "SET ROLE forge_agent_owner; \
             GRANT USAGE ON SCHEMA forge_agent TO homelab_mcp; \
             GRANT SELECT ON forge_agent.coding_tasks TO homelab_mcp; \
             RESET ROLE;",
        )
        .await
        .unwrap();
    });

    // 2. Run ROLLBACK preflight first, confirming live DB remains at M59.
    cluster.preflight_migrations().unwrap();
    let pre_max: i32 = rt.block_on(async {
        peer.query_one(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert_eq!(pre_max, 59);

    // 3. Execute full live upgrade twice (0060..HEAD + grant-runner.sql
    //    + verify.sql + verify-runner-privileges.sql) to prove both cutover
    //    correctness and re-run idempotency with 0091 as head.
    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    let check_sql = concat!(
        "SELECT (SELECT max(version) FROM forge_agent.schema_migrations) >= 91, ",
        "to_regclass('forge_agent.jenkins_events') IS NULL, ",
        "to_regclass('forge_agent.mail_threads') IS NULL, ",
        "to_regclass('forge_kernel.orchestrations') IS NOT NULL, ",
        "has_table_privilege('forge_agent', 'forge_agent.workspace_sync', 'INSERT'), ",
        "has_column_privilege(",
        "'forge_agent', 'forge_agent.workspace_sync', 'state', 'UPDATE'), ",
        "NOT has_table_privilege(",
        "'muse_events', 'forge_agent.jetstream_outbox', 'SELECT'), ",
        "has_table_privilege('muse_events', 'forge_agent.coding_tasks', 'SELECT'), ",
        "to_regclass('forge_kernel.work_items') IS NOT NULL, ",
        "NOT has_table_privilege('muse_events', 'forge_kernel.work_items', 'SELECT'), ",
        "NOT has_table_privilege('muse_events', 'forge_kernel.dora_metrics_v', 'SELECT'), ",
        "NOT has_table_privilege('homelab_mcp', 'forge_kernel.work_items', 'SELECT'), ",
        "NOT has_table_privilege('homelab_mcp', 'forge_kernel.dora_metrics_v', 'SELECT'), ",
        "NOT has_table_privilege('public', 'forge_kernel.work_items', 'SELECT'), ",
        "NOT has_table_privilege('public', 'forge_kernel.dora_metrics_v', 'SELECT'), ",
        "to_regclass('forge_kernel.project_claim_sequences') IS NOT NULL, ",
        "NOT has_table_privilege('muse_events', 'forge_kernel.project_claim_sequences', 'SELECT'), ",
        "NOT has_table_privilege('homelab_mcp', 'forge_kernel.project_claim_sequences', 'SELECT'), ",
        "NOT has_table_privilege('public', 'forge_kernel.project_claim_sequences', 'SELECT')",
    );
    rt.block_on(async {
        let row = peer.query_one(check_sql, &[]).await.unwrap();
        for idx in 0..19 {
            assert!(
                row.get::<_, bool>(idx),
                "live cutover invariant {idx} failed"
            );
        }
    });
}

async fn expect_scoped_sqlstate(
    client: &mut tokio_postgres::Client,
    owner: &str,
    boundary: &str,
    sql: &str,
    expected_sqlstate: &str,
    label: &str,
) {
    let tx = client.transaction().await.unwrap();
    tx.execute(
        "SELECT set_config('forge.kernel_owner', $1, true)",
        &[&owner],
    )
    .await
    .unwrap();
    tx.execute(
        "SELECT set_config('forge.kernel_boundary', $1, true)",
        &[&boundary],
    )
    .await
    .unwrap();
    let err = tx.batch_execute(sql).await.expect_err(&format!(
        "expected SQLSTATE {expected_sqlstate} for {label}"
    ));
    let actual = err.code().map(|code| code.code());
    assert_eq!(
        actual,
        Some(expected_sqlstate),
        "unexpected SQLSTATE for {label}: {err}"
    );
    let _ = tx.rollback().await;
}

#[test]
fn migration_0090_upgrades_from_0089_and_enforces_sdlc_febok_invariants() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start_provisioned().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let sql_dir = sql_dir();

    // 1. Seed a disposable PG16 cluster strictly through 0089 via the production
    //    apply.sql + grant-runner.sql path, with optional reader roles present.
    let apply_raw = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let m90_marker =
        "SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=90)";
    let m89_prefix = apply_raw
        .split_once(m90_marker)
        .expect("migration 90 marker in apply.sql")
        .0;
    let abs_mig = format!("\\i {}/migrations/", sql_dir.display());
    let apply_m89 = format!(
        "{}\nCOMMIT;\n",
        m89_prefix.replace("\\ir migrations/", &abs_mig)
    );
    let apply_m89_path = cluster.root.join("apply-up-to-m89.sql");
    std::fs::write(&apply_m89_path, apply_m89).unwrap();

    rt.block_on(async {
        peer.batch_execute(
            "CREATE ROLE muse_events LOGIN NOINHERIT; \
             CREATE ROLE homelab_mcp LOGIN NOINHERIT;",
        )
        .await
        .unwrap();
    });

    run_cluster_psql(
        &cluster,
        "postgres",
        &[
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            apply_m89_path.to_string_lossy().into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-muse-read-access.sql")
                .to_string_lossy()
                .into_owned(),
        ],
    );

    let pre_row = rt.block_on(async {
        peer.query_one(
            "SELECT max(version), to_regclass('forge_kernel.work_items') IS NULL \
             FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
    });
    assert_eq!(pre_row.get::<_, i32>(0), 89);
    assert!(pre_row.get::<_, bool>(1));

    // 2. Preflight ROLLBACK keeps head at 89; apply_and_verify twice advances
    //    cleanly to 90 and proves idempotency + M59 ACL compliance.
    cluster.preflight_migrations().unwrap();
    let after_preflight: i32 = rt.block_on(async {
        peer.query_one(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert_eq!(after_preflight, 89);

    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    let mut agent = rt.block_on(cluster.connect("forge_agent")).unwrap();
    rt.block_on(async {
        // 3. Taxonomy seed: exact 23 spec SS5.1 codes visible under scoped RLS.
        {
            let tx = agent.transaction().await.unwrap();
            tx.execute(
                "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                        set_config('forge.kernel_boundary', 'internal', true)",
                &[],
            )
            .await
            .unwrap();
            let rows = tx
                .query(
                    "SELECT code FROM forge_kernel.defect_taxonomy ORDER BY code",
                    &[],
                )
                .await
                .unwrap();
            let actual: BTreeSet<String> = rows.into_iter().map(|r| r.get(0)).collect();
            let expected: BTreeSet<String> = EXPECTED_DEFECT_TAXONOMY_CODES
                .iter()
                .map(|c| (*c).to_string())
                .collect();
            assert_eq!(actual.len(), 23, "defect_taxonomy must contain 23 codes");
            assert_eq!(actual, expected, "defect_taxonomy codes drifted from SS5.1");
            tx.commit().await.unwrap();
        }

        // 4. 7-state CHECK: invalid state rejected; all 7 valid states accepted.
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state) \
             VALUES ('owner-a', 'homelab', 'bad state', 'waiting_authorization')",
            "23514",
            "invalid work_state outside locked 7-state set",
        )
        .await;

        // 5. Terminal-closure biconditional CHECK: reject every mismatched pair.
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state) \
             VALUES ('owner-a', 'homelab', 'done without closure', 'done')",
            "23514",
            "work_state='done' without terminal_outcome and settled_at",
        )
        .await;
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, terminal_outcome) \
             VALUES ('owner-a', 'homelab', 'done without settled_at', 'done', 'completed')",
            "23514",
            "work_state='done' missing settled_at",
        )
        .await;
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, settled_at) \
             VALUES ('owner-a', 'homelab', 'done without outcome', 'done', clock_timestamp())",
            "23514",
            "work_state='done' missing terminal_outcome",
        )
        .await;
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, terminal_outcome, settled_at) \
             VALUES ('owner-a', 'homelab', 'non-done with closure', 'queued', 'completed', clock_timestamp())",
            "23514",
            "work_state<>'done' with terminal_outcome and settled_at",
        )
        .await;
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, terminal_outcome) \
             VALUES ('owner-a', 'homelab', 'non-done with outcome only', 'in_progress', 'cancelled')",
            "23514",
            "work_state<>'done' with dangling terminal_outcome",
        )
        .await;
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, terminal_outcome, settled_at) \
             VALUES ('owner-a', 'homelab', 'bad outcome', 'done', 'aborted', clock_timestamp())",
            "23514",
            "invalid terminal_outcome outside completed/cancelled",
        )
        .await;

        // 6. Seed valid work items across all 7 states, stage facts, dependencies,
        //    block decisions, DefectRca, requirement_contracts, comprehension_manifests.
        let upstream_id = uuid::Uuid::new_v4();
        let downstream_id = uuid::Uuid::new_v4();
        let third_id = uuid::Uuid::new_v4();
        let tree_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let tree_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let digest_a = "1111111111111111111111111111111111111111111111111111111111111111";
        let digest_b = "2222222222222222222222222222222222222222222222222222222222222222";

        {
            let tx = agent.transaction().await.unwrap();
            tx.execute(
                "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                        set_config('forge.kernel_boundary', 'internal', true)",
                &[],
            )
            .await
            .unwrap();

            tx.execute(
                "INSERT INTO forge_kernel.work_items \
                 (work_item_id, owner_id, project_alias, visibility_boundary, work_key, title, work_state, candidate_tree_sha) \
                 VALUES ($1, 'owner-a', 'homelab', 'internal', 'Q15-UP', 'Upstream slice', 'stage2_main', $2)",
                &[&upstream_id, &tree_a],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.work_items \
                 (work_item_id, owner_id, project_alias, visibility_boundary, work_key, title, work_state, candidate_tree_sha) \
                 VALUES ($1, 'owner-a', 'homelab', 'internal', 'Q15-DOWN', 'Downstream slice', 'queued', $2)",
                &[&downstream_id, &tree_b],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.work_items \
                 (work_item_id, owner_id, project_alias, visibility_boundary, work_key, title, work_state) \
                 VALUES ($1, 'owner-a', 'homelab', 'internal', 'Q15-THIRD', 'Third slice', 'in_progress')",
                &[&third_id],
            )
            .await
            .unwrap();
            for state in ["stage1_verify", "stage3_rc", "stage4_qa"] {
                tx.execute(
                    "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state) \
                     VALUES ('owner-a', 'homelab', $1, $2)",
                    &[&format!("item-{state}"), &state],
                )
                .await
                .unwrap();
            }
            for outcome in ["completed", "cancelled"] {
                tx.execute(
                    "INSERT INTO forge_kernel.work_items \
                     (owner_id, project_alias, title, work_state, terminal_outcome, settled_at) \
                     VALUES ('owner-a', 'homelab', $1, 'done', $2, clock_timestamp())",
                    &[&format!("done-{outcome}"), &outcome],
                )
                .await
                .unwrap();
            }

            // Work dependency defaults required_stage_fact to 'merged' and unlocks
            // downstream when upstream has 'merged' fact even while work_state <> 'done'.
            tx.execute(
                "INSERT INTO forge_kernel.work_dependencies \
                 (owner_id, project_alias, work_item_id, depends_on_work_item_id) \
                 VALUES ('owner-a', 'homelab', $1, $2)",
                &[&downstream_id, &upstream_id],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.work_dependencies \
                 (owner_id, project_alias, work_item_id, depends_on_work_item_id) \
                 VALUES ('owner-a', 'homelab', $1, $2)",
                &[&third_id, &downstream_id],
            )
            .await
            .unwrap();

            let unsat: (String, bool) = {
                let row = tx
                    .query_one(
                        "SELECT required_stage_fact, satisfied \
                         FROM forge_kernel.work_dependency_satisfaction_v \
                         WHERE work_item_id = $1 AND depends_on_work_item_id = $2",
                        &[&downstream_id, &upstream_id],
                    )
                    .await
                    .unwrap();
                (row.get(0), row.get(1))
            };
            assert_eq!(unsat.0, "merged");
            assert!(!unsat.1);

            for fact in EXPECTED_STAGE_FACTS {
                tx.execute(
                    "INSERT INTO forge_kernel.stage_facts \
                     (owner_id, project_alias, candidate_tree_sha, work_item_id, stage_fact, actor_id, evidence_ref) \
                     VALUES ('owner-a', 'homelab', $1, $2, $3, 'forge_branch_guardian', $4)",
                    &[&tree_a, &upstream_id, &fact, &format!("evidence://{fact}")],
                )
                .await
                .unwrap();
            }

            let sat: bool = tx
                .query_one(
                    "SELECT satisfied FROM forge_kernel.work_dependency_satisfaction_v \
                     WHERE work_item_id = $1 AND depends_on_work_item_id = $2",
                    &[&downstream_id, &upstream_id],
                )
                .await
                .unwrap()
                .get(0);
            assert!(
                sat,
                "downstream must unlock on stage_fact='merged' while upstream work_state='stage2_main'"
            );

            // Transition block decisions (including open + resolved authorization_gate).
            tx.execute(
                "INSERT INTO forge_kernel.transition_block_decisions \
                 (owner_id, project_alias, work_item_id, transition, block_kind, rule_id, policy_version, evidence_ref, resolution) \
                 VALUES \
                 ('owner-a', 'homelab', $1, 'queued->in_progress', 'unmet_dependency', 'dep.merged', 'v1', 'ev://dep', 'wait for merge'), \
                 ('owner-a', 'homelab', $1, 'stage1->stage2', 'stage_failure', 'ci.order1', 'v1', 'ev://ci', 'fix tests'), \
                 ('owner-a', 'homelab', $1, 'stage3->stage4', 'authorization_gate', 'gate.owner_signoff', 'v1', 'ev://gate1', 'awaiting owner')",
                &[&downstream_id],
            )
            .await
            .unwrap();
            tx.execute(
                "INSERT INTO forge_kernel.transition_block_decisions \
                 (owner_id, project_alias, work_item_id, transition, block_kind, rule_id, policy_version, evidence_ref, resolution, blocked_at, resolved_at, resolved_by) \
                 VALUES \
                 ('owner-a', 'homelab', $1, 'stage2->stage3', 'authorization_gate', 'gate.release', 'v1', 'ev://gate2', 'approved', clock_timestamp() - interval '60 seconds', clock_timestamp(), 'leonardo')",
                &[&upstream_id],
            )
            .await
            .unwrap();

            // DefectRca + requirement_contracts + comprehension_manifests.
            tx.execute(
                "INSERT INTO forge_kernel.defect_rcas \
                 (owner_id, project_alias, work_item_id, candidate_tree_sha, introduced_in, discovery_source, caught_at_stage, expected_catch_stage, defect_codes, escape_root_cause, stage_ratchet_test, created_by) \
                 VALUES ('owner-a', 'homelab', $1, $2, 'stage0_author', 'qa', 'stage4_qa', 'stage1_verify', ARRAY['GOV-03', 'TST-03'], 'conflated state with fact', 'schema_rollout::terminal_closure', 'forge_agent')",
                &[&upstream_id, &tree_a],
            )
            .await
            .unwrap();

            let contract_id: uuid::Uuid = tx
                .query_one(
                    "INSERT INTO forge_kernel.requirement_contracts \
                     (owner_id, project_alias, work_item_id, actor, capability, spec_digest, authored_by) \
                     VALUES ('owner-a', 'homelab', $1, 'operator', 'kernel schema root', $2, 'agy') \
                     RETURNING contract_id",
                    &[&upstream_id, &digest_a],
                )
                .await
                .unwrap()
                .get(0);

            tx.execute(
                "INSERT INTO forge_kernel.comprehension_manifests \
                 (owner_id, project_alias, work_item_id, contract_id, base_commit_oid, manifest_digest, authored_by) \
                 VALUES ('owner-a', 'homelab', $1, $2, $3, $4, 'agy')",
                &[&upstream_id, &contract_id, &tree_a, &digest_b],
            )
            .await
            .unwrap();

            // Verify all DORA-5 + TOC + escape views return valid rows for owner-a.
            let dora_deploys: i64 = tx
                .query_one(
                    "SELECT deployment_count FROM forge_kernel.dora_metrics_v \
                     WHERE owner_id = 'owner-a' AND project_alias = 'homelab'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(dora_deploys, 1);

            let wip_rows: i64 = tx
                .query_one(
                    "SELECT count(*) FROM forge_kernel.toc_wip_aging_v WHERE owner_id = 'owner-a'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            assert!(wip_rows >= 5);

            let gate_summary = tx
                .query_one(
                    "SELECT total_gate_decisions, open_gate_decisions, resolved_gate_decisions \
                     FROM forge_kernel.toc_authorization_gate_summary_v \
                     WHERE owner_id = 'owner-a' AND project_alias = 'homelab'",
                    &[],
                )
                .await
                .unwrap();
            assert_eq!(gate_summary.get::<_, i64>(0), 2);
            assert_eq!(gate_summary.get::<_, i64>(1), 1);
            assert_eq!(gate_summary.get::<_, i64>(2), 1);

            let escape_rows: i64 = tx
                .query_one(
                    "SELECT count(*) FROM forge_kernel.defect_escape_distribution_v \
                     WHERE owner_id = 'owner-a' AND expected_catch_stage = 'stage1_verify' AND caught_at_stage = 'stage4_qa'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(escape_rows, 2);

            tx.commit().await.unwrap();
        }

        // 7. Negative CHECK/trigger assertions: block_kind, stage_facts append-only,
        //    work_dependencies cycle & invalid fact, unknown defect_taxonomy code.
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            &format!(
                "INSERT INTO forge_kernel.transition_block_decisions \
                 (owner_id, project_alias, work_item_id, transition, block_kind, rule_id, policy_version) \
                 VALUES ('owner-a', 'homelab', '{upstream_id}', 'stage1->stage2', 'manual_pause', 'r1', 'v1')"
            ),
            "23514",
            "invalid block_kind outside 3 allowed values",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            &format!(
                "INSERT INTO forge_kernel.stage_facts \
                 (owner_id, project_alias, candidate_tree_sha, stage_fact, actor_id, evidence_ref) \
                 VALUES ('owner-a', 'homelab', '{tree_b}', 'done', 'agy', 'ev://bad')"
            ),
            "23514",
            "invalid stage_fact='done'",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "UPDATE forge_kernel.stage_facts SET evidence_ref = 'mutated'",
            "42501",
            "stage_facts UPDATE forbidden for runtime role",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            &format!(
                "INSERT INTO forge_kernel.work_dependencies \
                 (owner_id, project_alias, work_item_id, depends_on_work_item_id, required_stage_fact) \
                 VALUES ('owner-a', 'homelab', '{upstream_id}', '{third_id}', 'merged')"
            ),
            "23514",
            "work_dependencies 3-node cycle rejected",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            &format!(
                "INSERT INTO forge_kernel.work_dependencies \
                 (owner_id, project_alias, work_item_id, depends_on_work_item_id, required_stage_fact) \
                 VALUES ('owner-a', 'homelab', '{upstream_id}', '{third_id}', 'done')"
            ),
            "23514",
            "work_dependencies required_stage_fact='done' rejected",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            &format!(
                "INSERT INTO forge_kernel.defect_rcas \
                 (owner_id, project_alias, work_item_id, introduced_in, discovery_source, caught_at_stage, expected_catch_stage, defect_codes, escape_root_cause, created_by) \
                 VALUES ('owner-a', 'homelab', '{upstream_id}', 'stage0', 'qa', 'stage4_qa', 'stage1_verify', ARRAY['NOPE-99'], 'unknown code', 'agy')"
            ),
            "23503",
            "defect_rcas unknown defect_taxonomy code rejected",
        )
        .await;

        // 8. RLS + PG16 security_invoker=true isolation across owners and boundaries.
        for (owner, boundary) in [("owner-b", "internal"), ("owner-a", "external")] {
            let tx = agent.transaction().await.unwrap();
            tx.execute(
                "SELECT set_config('forge.kernel_owner', $1, true), \
                        set_config('forge.kernel_boundary', $2, true)",
                &[&owner, &boundary],
            )
            .await
            .unwrap();
            for view in M0090_VIEWS {
                let count: i64 = tx
                    .query_one(&format!("SELECT count(*) FROM forge_kernel.{view}"), &[])
                    .await
                    .unwrap()
                    .get(0);
                assert_eq!(
                    count, 0,
                    "view forge_kernel.{view} leaked internal owner-a rows to ({owner}, {boundary})"
                );
            }
            tx.commit().await.unwrap();
        }
    });
}

/// Offline M0090 SQL contract verifier so rollout-test assertions (7-state CHECK,
/// terminal-closure biconditional CHECK, block_kind CHECK, 23-code taxonomy seed,
/// append-only stage facts, security_invoker views, RLS, and M59 ACL revokes) are
/// validated directly even when disposable PG16 binaries are absent in an offline pod.
fn verify_m0090_sql_contract(
    m0090_sql: &str,
    apply_sql: &str,
    grant_runner_sql: &str,
    verify_sql: &str,
    verify_m0090_sql: &str,
) -> Result<(), String> {
    let compact: String = m0090_sql.split_whitespace().collect::<Vec<_>>().join(" ");

    // 1. Registered in apply.sql, grant-runner.sql, and verify.sql.
    if !apply_sql.contains("\\ir migrations/0090_sdlc_febok_kernel.sql")
        || !apply_sql.contains("(90,'sdlc_febok_kernel')")
    {
        return Err("apply.sql must register migration 90 (sdlc_febok_kernel)".into());
    }
    if !grant_runner_sql.contains("version=90 AND name='sdlc_febok_kernel'") {
        return Err("grant-runner.sql must guard M0090 grants on version=90".into());
    }
    if !verify_sql.contains("\\ir verify-sdlc-febok-kernel.sql") {
        return Err("verify.sql must include verify-sdlc-febok-kernel.sql".into());
    }
    if !verify_m0090_sql.contains("version = 90 AND name = 'sdlc_febok_kernel'") {
        return Err("verify-sdlc-febok-kernel.sql must check version 90".into());
    }

    // 2. Locked closed 7-state WorkState CHECK.
    let state_check_needle = "CONSTRAINT work_items_work_state_check CHECK (work_state IN (";
    let state_start = compact
        .find(state_check_needle)
        .ok_or_else(|| "missing work_items_work_state_check".to_string())?
        + state_check_needle.len();
    let state_end = compact[state_start..]
        .find("))")
        .ok_or_else(|| "unterminated work_items_work_state_check".to_string())?
        + state_start;
    let parsed_states: Vec<String> = compact[state_start..state_end]
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .collect();
    let expected_states: Vec<String> = EXPECTED_WORK_STATES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if parsed_states != expected_states {
        return Err(format!(
            "7-state WorkState CHECK drift: expected {expected_states:?}, got {parsed_states:?}"
        ));
    }

    // 3. Terminal-closure biconditional CHECK + terminal_outcome CHECK + active-WIP index.
    let closure_needle =
        "CHECK ((work_state = 'done') = (terminal_outcome IS NOT NULL AND settled_at IS NOT NULL))";
    if !compact.contains(closure_needle) {
        return Err(
            "missing terminal-closure biconditional CHECK on forge_kernel.work_items".into(),
        );
    }
    if !compact.contains("CHECK (terminal_outcome IN ('completed', 'cancelled'))") {
        return Err("missing terminal_outcome CHECK ('completed', 'cancelled')".into());
    }
    if !compact.contains("WHERE work_state <> 'done'") {
        return Err("missing active-WIP partial index WHERE work_state <> 'done'".into());
    }

    // 4. Five append-only stage facts + append-only guard trigger + no UPDATE/DELETE runtime grant.
    let fact_needle = "CONSTRAINT stage_facts_kind_check CHECK (stage_fact IN (";
    let fact_start = compact
        .find(fact_needle)
        .ok_or_else(|| "missing stage_facts_kind_check".to_string())?
        + fact_needle.len();
    let fact_end = compact[fact_start..]
        .find("))")
        .ok_or_else(|| "unterminated stage_facts_kind_check".to_string())?
        + fact_start;
    let parsed_facts: Vec<String> = compact[fact_start..fact_end]
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .collect();
    let expected_facts: Vec<String> = EXPECTED_STAGE_FACTS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if parsed_facts != expected_facts {
        return Err(format!(
            "stage_facts_kind_check drift: expected {expected_facts:?}, got {parsed_facts:?}"
        ));
    }
    if !compact.contains("BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.stage_facts") {
        return Err(
            "missing append-only mutation guard trigger on forge_kernel.stage_facts".into(),
        );
    }
    if compact.contains("UPDATE ON forge_kernel.stage_facts")
        || compact.contains("DELETE ON forge_kernel.stage_facts")
    {
        return Err("stage_facts must not grant UPDATE or DELETE to runtime roles".into());
    }

    // 5. transition_block_decisions block_kind CHECK + AuthorizationGate dwell expression.
    let block_needle =
        "CONSTRAINT transition_block_decisions_block_kind_check CHECK (block_kind IN (";
    let block_start = compact
        .find(block_needle)
        .ok_or_else(|| "missing transition_block_decisions_block_kind_check".to_string())?
        + block_needle.len();
    let block_end = compact[block_start..]
        .find("))")
        .ok_or_else(|| "unterminated transition_block_decisions_block_kind_check".to_string())?
        + block_start;
    let parsed_blocks: Vec<String> = compact[block_start..block_end]
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .collect();
    let expected_blocks: Vec<String> = EXPECTED_BLOCK_KINDS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if parsed_blocks != expected_blocks {
        return Err(format!(
            "block_kind CHECK drift: expected {expected_blocks:?}, got {parsed_blocks:?}"
        ));
    }
    if !compact.contains("COALESCE(tbd.resolved_at, pg_catalog.clock_timestamp()) - tbd.blocked_at")
        || !compact.contains("WHERE tbd.block_kind = 'authorization_gate'")
    {
        return Err(
            "missing AuthorizationGate dwell interval formula in transition_block_decisions view"
                .into(),
        );
    }

    // 6. work_dependencies keys on required_stage_fact default 'merged' (never 'done').
    if !compact.contains("required_stage_fact text NOT NULL DEFAULT 'merged'") {
        return Err("work_dependencies.required_stage_fact must default to 'merged'".into());
    }

    // 7. Exact 23 spec SS5.1 defect_taxonomy codes seeded verbatim.
    let tax_marker =
        "INSERT INTO forge_kernel.defect_taxonomy (code, category, label, description) VALUES";
    let tax_start = compact
        .find(tax_marker)
        .ok_or_else(|| "missing defect_taxonomy seed INSERT".to_string())?
        + tax_marker.len();
    let tax_end = compact[tax_start..]
        .find("ON CONFLICT (code) DO NOTHING;")
        .ok_or_else(|| "unterminated defect_taxonomy seed INSERT".to_string())?
        + tax_start;
    let mut seeded_codes = Vec::new();
    let mut rest = &compact[tax_start..tax_end];
    while let Some(idx) = rest.find("('") {
        let after = &rest[idx + 2..];
        let Some(end_q) = after.find('\'') else {
            break;
        };
        seeded_codes.push(after[..end_q].to_string());
        rest = &after[end_q + 1..];
    }
    let seeded_set: BTreeSet<String> = seeded_codes.iter().cloned().collect();
    let expected_set: BTreeSet<String> = EXPECTED_DEFECT_TAXONOMY_CODES
        .iter()
        .map(|c| (*c).to_string())
        .collect();
    if seeded_codes.len() != 23 || seeded_set != expected_set {
        return Err(format!(
            "defect_taxonomy seed mismatch: expected 23 exact codes, got {} ({seeded_codes:?})",
            seeded_codes.len()
        ));
    }

    // 8. M59 DEFAULT-ACL GUARD: every new base table enables RLS + owner/boundary policy,
    //    every new view sets WITH (security_invoker = true), and PUBLIC + muse_events +
    //    homelab_mcp are explicitly revoked.
    for table in M0090_BASE_TABLES {
        let rls_stmt = format!("ALTER TABLE forge_kernel.{table} ENABLE ROW LEVEL SECURITY;");
        if !compact.contains(&rls_stmt) {
            return Err(format!("missing RLS enablement for forge_kernel.{table}"));
        }
        let policy_stmt =
            format!("CREATE POLICY {table}_boundary_isolation ON forge_kernel.{table}");
        if !compact.contains(&policy_stmt) {
            return Err(format!(
                "missing boundary RLS policy for forge_kernel.{table}"
            ));
        }
    }
    for view in M0090_VIEWS {
        let view_stmt =
            format!("CREATE VIEW forge_kernel.{view} WITH (security_invoker = true) AS");
        if !compact.contains(&view_stmt) {
            return Err(format!(
                "view forge_kernel.{view} must declare WITH (security_invoker = true)"
            ));
        }
    }
    if !compact.contains("REVOKE ALL ON TABLE") || !compact.contains("FROM PUBLIC;") {
        return Err("missing explicit REVOKE ALL ON TABLE ... FROM PUBLIC in 0090".into());
    }
    if !compact.contains("ARRAY['muse_events', 'homelab_mcp']") {
        return Err(
            "missing conditional REVOKE ALL for muse_events and homelab_mcp in 0090".into(),
        );
    }
    for rel in M0090_BASE_TABLES.iter().chain(M0090_VIEWS.iter()) {
        let fq = format!("forge_kernel.{rel}");
        if compact.matches(&fq).count() < 3 {
            return Err(format!(
                "expected {fq} to appear in CREATE + PUBLIC revoke + optional-reader revoke"
            ));
        }
    }
    for func in M0090_FUNCTIONS {
        let fq = format!("forge_kernel.{func}");
        if compact.matches(&fq).count() < 3 {
            return Err(format!(
                "expected function {fq} to appear in CREATE + PUBLIC revoke + optional-reader revoke"
            ));
        }
    }

    Ok(())
}

#[test]
fn migration_0090_offline_rollout_contract_and_fail_first_mutations() {
    let dir = sql_dir();
    let m0090 = std::fs::read_to_string(dir.join("migrations/0090_sdlc_febok_kernel.sql")).unwrap();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let grant_runner = std::fs::read_to_string(dir.join("management/grant-runner.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();
    let verify_m0090 =
        std::fs::read_to_string(dir.join("management/verify-sdlc-febok-kernel.sql")).unwrap();

    // Positive: actual checked-in M0090 satisfies every invariant.
    verify_m0090_sql_contract(&m0090, &apply, &grant_runner, &verify, &verify_m0090)
        .expect("checked-in M0090 must satisfy full rollout contract");

    // Negative / fail-first proofs: removing any locked invariant MUST fail the verifier.
    let no_7_state = m0090.replace("'stage4_qa',", "");
    assert!(
        verify_m0090_sql_contract(&no_7_state, &apply, &grant_runner, &verify, &verify_m0090)
            .unwrap_err()
            .contains("7-state WorkState CHECK drift")
    );

    let no_closure = m0090.replace(
        "CHECK ((work_state = 'done') = (terminal_outcome IS NOT NULL AND settled_at IS NOT NULL))",
        "CHECK (true)",
    );
    assert!(
        verify_m0090_sql_contract(&no_closure, &apply, &grant_runner, &verify, &verify_m0090)
            .unwrap_err()
            .contains("terminal-closure biconditional CHECK")
    );

    let no_block_kind = m0090.replace("'authorization_gate'", "'other_gate'");
    assert!(verify_m0090_sql_contract(
        &no_block_kind,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0090
    )
    .unwrap_err()
    .contains("block_kind CHECK drift"));

    let only_22_codes = m0090.replace(
        "    ('GOV-03', 'GOV', 'State and stage-fact conflation', 'Lifecycle work_state conflated with append-only stage facts or gates')\n",
        "",
    );
    assert!(verify_m0090_sql_contract(
        &only_22_codes,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0090
    )
    .unwrap_err()
    .contains("defect_taxonomy seed mismatch"));

    let no_sec_invoker = m0090.replace("WITH (security_invoker = true)", "");
    assert!(verify_m0090_sql_contract(
        &no_sec_invoker,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0090
    )
    .unwrap_err()
    .contains("security_invoker = true"));

    let no_acl_guard = m0090.replace("ARRAY['muse_events', 'homelab_mcp']", "ARRAY[]::text[]");
    assert!(verify_m0090_sql_contract(
        &no_acl_guard,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0090
    )
    .unwrap_err()
    .contains("muse_events and homelab_mcp"));
}

#[test]
fn migration_0091_upgrades_from_0090_and_enforces_work_queue_invariants() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start_provisioned().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let sql_dir = sql_dir();

    // 1. Seed a disposable PG16 cluster strictly through 0090 with optional reader roles.
    let apply_raw = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let m91_marker =
        "SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=91)";
    let m90_prefix = apply_raw
        .split_once(m91_marker)
        .expect("migration 91 marker in apply.sql")
        .0;
    let abs_mig = format!("\\i {}/migrations/", sql_dir.display());
    let apply_m90 = format!(
        "{}\nCOMMIT;\n",
        m90_prefix.replace("\\ir migrations/", &abs_mig)
    );
    let apply_m90_path = cluster.root.join("apply-up-to-m90.sql");
    std::fs::write(&apply_m90_path, apply_m90).unwrap();

    rt.block_on(async {
        peer.batch_execute(
            "CREATE ROLE muse_events LOGIN NOINHERIT; \
             CREATE ROLE homelab_mcp LOGIN NOINHERIT;",
        )
        .await
        .unwrap();
    });

    run_cluster_psql(
        &cluster,
        "postgres",
        &[
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            apply_m90_path.to_string_lossy().into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-muse-read-access.sql")
                .to_string_lossy()
                .into_owned(),
        ],
    );

    let pre_row = rt.block_on(async {
        peer.query_one(
            "SELECT max(version), to_regclass('forge_kernel.project_claim_sequences') IS NULL \
             FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
    });
    assert_eq!(pre_row.get::<_, i32>(0), 90);
    assert!(pre_row.get::<_, bool>(1));

    // 2. Preflight ROLLBACK leaves head at 90; apply_and_verify twice advances to 91 idempotently.
    cluster.preflight_migrations().unwrap();
    let after_preflight: i32 = rt.block_on(async {
        peer.query_one(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert_eq!(after_preflight, 90);

    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    let head: i32 = rt.block_on(async {
        peer.query_one(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert!(
        head >= 91,
        "schema_rollout head must reach at least migration 91 (got {head})"
    );

    // 3. Enroll test principals and capability grants for live PgWorkQueueStore checks.
    rt.block_on(async {
        peer.batch_execute(
            "INSERT INTO forge_kernel.principals (principal_id, principal_kind, owner_id, visibility_boundary, active) \
             VALUES \
               ('forge_coding_worker:agy', 'worker', 'owner-a', 'internal', true), \
               ('forge_coding_worker:codex', 'worker', 'owner-a', 'internal', true), \
               ('forge_gpu_worker', 'worker', 'owner-a', 'internal', true); \
             INSERT INTO forge_kernel.capability_grants (grant_id, principal_id, owner_id, project_alias, capability, visibility_boundary) \
             VALUES \
               ('00000000-0000-4000-8000-000000000001', 'forge_coding_worker:agy', 'owner-a', 'homelab', 'coding.task.execute', 'internal'), \
               ('00000000-0000-4000-8000-000000000002', 'forge_coding_worker:codex', 'owner-a', 'homelab', 'coding.task.execute', 'internal'), \
               ('00000000-0000-4000-8000-000000000003', 'forge_gpu_worker', 'owner-a', 'homelab', 'gpu.inference.execute', 'internal');",
        )
        .await
        .unwrap();
    });

    // 4. Negative CHECK & FK guards on migration 0091 columns.
    let mut agent = rt.block_on(cluster.connect("forge_agent")).unwrap();
    rt.block_on(async {
        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, claimed_by, claimed_at) \
             VALUES ('owner-a', 'homelab', 'queued with claim', 'queued', 'forge_coding_worker:agy', clock_timestamp())",
            "23514",
            "queued row cannot carry claimed_by",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, claimed_by) \
             VALUES ('owner-a', 'homelab', 'unpaired claim', 'in_progress', 'forge_coding_worker:agy')",
            "23514",
            "claimed_by without claimed_at rejected",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, work_state, claimed_by, claimed_at) \
             VALUES ('owner-a', 'homelab', 'unknown principal', 'in_progress', 'unenrolled:worker', clock_timestamp())",
            "23503",
            "claimed_by must reference forge_kernel.principals",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.work_items (owner_id, project_alias, title, intake_kind) \
             VALUES ('owner-a', 'homelab', 'bad intake', 'legacy.intake@0')",
            "23514",
            "unsupported intake_kind rejected",
        )
        .await;

        expect_scoped_sqlstate(
            &mut agent,
            "owner-a",
            "internal",
            "INSERT INTO forge_kernel.project_claim_sequences (owner_id, project_alias, claim_seq) \
             VALUES ('owner-a', 'homelab', -1)",
            "23514",
            "negative claim_seq rejected",
        )
        .await;
    });

    // 5. End-to-end PgWorkQueueStore checks on real PG16:
    //    - touched_files overlap inserts 'merged' dependency (disjoint inserts none)
    //    - capability mismatch never claims
    //    - SKIP LOCKED skips row locked by another PG16 transaction
    //    - virtual-round aging drops dynamic_rank at round 3
    //    - authorization_gate preserves work_state
    //    - stage advancement gated on stage_facts + atomic terminal closure
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("owner-a")
    };
    let store = PgWorkQueueStore::new(worker_cfg, VisibilityBoundary::Internal);
    let now_ms = 1_797_000_000_000i64;

    let enq_a = match store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("PG-A".into()),
            work_kind: WorkItemKind::Feature,
            title: "PG Slice A".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/shared.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("pg-a".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms,
        }))
        .unwrap()
    {
        WorkQueueResponse::Enqueued(e) => e,
        _ => panic!("expected Enqueued"),
    };
    assert_eq!(enq_a.item.enqueued_at_claim_seq, 0);
    assert_eq!(enq_a.item.intake_kind, Some(IntakeKind::WorkBacklogEnqueue));

    // Overlapping touched_files inserts 'merged' edge to A.
    let enq_b = match store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("PG-B".into()),
            work_kind: WorkItemKind::Feature,
            title: "PG Slice B overlaps A".into(),
            base_rank: 1,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/shared.rs".into(), "src/b.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("pg-b".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms + 10,
        }))
        .unwrap()
    {
        WorkQueueResponse::Enqueued(e) => e,
        _ => panic!("expected Enqueued"),
    };
    assert_eq!(enq_b.auto_dependency_ids, vec![enq_a.item.work_item_id]);

    // Disjoint touched_files inserts zero edges.
    let enq_c = match store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("PG-C".into()),
            work_kind: WorkItemKind::Feature,
            title: "PG Slice C disjoint".into(),
            base_rank: 20,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/only_c.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("pg-c".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms + 20,
        }))
        .unwrap()
    {
        WorkQueueResponse::Enqueued(e) => e,
        _ => panic!("expected Enqueued"),
    };
    assert!(enq_c.auto_dependency_ids.is_empty());

    // Enqueue a lower-priority item at claim_seq = 0 (base_rank = 30) to verify
    // pure-SQL virtual-round aging drops its dynamic_rank to 29 at claim_seq = 3.
    let enq_aged = match store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("PG-AGED".into()),
            work_kind: WorkItemKind::Feature,
            title: "PG Slice Aged".into(),
            base_rank: 30,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/aged.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("pg-aged".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms + 25,
        }))
        .unwrap()
    {
        WorkQueueResponse::Enqueued(e) => e,
        _ => panic!("expected Enqueued"),
    };
    assert_eq!(enq_aged.item.enqueued_at_claim_seq, 0);
    assert!(enq_aged.auto_dependency_ids.is_empty());

    // Capability mismatch (gpu worker cannot claim coding.task.execute).
    let gpu_claim = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_gpu_worker".into(),
            lease_token: uuid::Uuid::new_v4(),
            lease_ttl_secs: 300,
            now_unix_ms: now_ms + 30,
            workspace_binding: None,
        }))
        .unwrap();
    assert_eq!(gpu_claim, WorkQueueResponse::Claimed(None));

    // Real PG16 FOR UPDATE SKIP LOCKED under live row lock contention:
    // Lock A in a separate transaction; codex skips A (and blocked B) and claims C!
    let mut blocker = rt.block_on(cluster.connect("forge_agent")).unwrap();
    rt.block_on(async {
        let tx = blocker.transaction().await.unwrap();
        tx.execute(
            "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                    set_config('forge.kernel_boundary', 'internal', true)",
            &[],
        )
        .await
        .unwrap();
        let locked_id: uuid::Uuid = tx
            .query_one(
                "SELECT work_item_id FROM forge_kernel.work_items \
                  WHERE work_item_id = $1 FOR UPDATE",
                &[&enq_a.item.work_item_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(locked_id, enq_a.item.work_item_id);

        let store_clone = store.clone();
        let claimed_while_locked = std::thread::spawn(move || {
            store_clone
                .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
                    project_alias: "homelab".into(),
                    principal_id: "forge_coding_worker:codex".into(),
                    lease_token: uuid::Uuid::new_v4(),
                    lease_ttl_secs: 300,
                    now_unix_ms: now_ms + 40,
                    workspace_binding: None,
                }))
                .unwrap()
        })
        .join()
        .unwrap();
        let WorkQueueResponse::Claimed(Some(claimed_c)) = claimed_while_locked else {
            panic!("SKIP LOCKED must skip locked A and claim C");
        };
        assert_eq!(claimed_c.item.work_item_id, enq_c.item.work_item_id);
        assert_eq!(claimed_c.claim_seq_after, 1);

        tx.rollback().await.unwrap();
    });

    // Claim A, advance to stage1_verify, record 'merged', advance to stage2_main,
    // verify authorization_gate preserves stage2_main, resolve gate, cancel C atomically.
    let WorkQueueResponse::Claimed(Some(claimed_a)) = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token: uuid::Uuid::new_v4(),
            lease_ttl_secs: 300,
            now_unix_ms: now_ms + 50,
            workspace_binding: None,
        }))
        .unwrap()
    else {
        panic!("expected A to be claimed");
    };
    assert_eq!(claimed_a.item.work_item_id, enq_a.item.work_item_id);
    assert_eq!(claimed_a.claim_seq_after, 2);

    let tree_a = "c".repeat(40);
    let WorkQueueResponse::Advanced(a_s1) = store
        .execute(WorkQueueRequest::AdvanceStage(AdvanceStageInput {
            work_item_id: claimed_a.item.work_item_id,
            expected_version: claimed_a.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree_a.clone()),
            candidate_commit_oid: None,
            now_unix_ms: now_ms + 60,
        }))
        .unwrap()
    else {
        panic!("expected Advanced");
    };

    // Advancing without 'merged' fails cleanly.
    assert_eq!(
        store.execute(WorkQueueRequest::AdvanceStage(AdvanceStageInput {
            work_item_id: a_s1.work_item_id,
            expected_version: a_s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: now_ms + 70,
        })),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: a_s1.work_item_id,
            target_state: WorkState::Stage2Main,
            missing_fact: StageFact::Merged,
        })
    );

    store
        .execute(WorkQueueRequest::RecordStageFact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree_a.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(a_s1.work_item_id),
            stage_fact: StageFact::Merged,
            actor_id: "forge-ci".into(),
            evidence_ref: "ev://pg-merged".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: now_ms + 80,
        }))
        .unwrap();

    let WorkQueueResponse::Advanced(a_s2) = store
        .execute(WorkQueueRequest::AdvanceStage(AdvanceStageInput {
            work_item_id: a_s1.work_item_id,
            expected_version: a_s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: now_ms + 90,
        }))
        .unwrap()
    else {
        panic!("expected stage2_main");
    };

    // Open authorization gate on A at stage2_main -> work_state remains stage2_main.
    let WorkQueueResponse::BlockOpened(gate) = store
        .execute(WorkQueueRequest::OpenBlockDecision(
            OpenBlockDecisionInput {
                decision_id: None,
                work_item_id: a_s2.work_item_id,
                correlation_id: None,
                transition: "stage2_main->stage3_rc".into(),
                to_state: Some(WorkState::Stage3Rc),
                block_kind: BlockKind::AuthorizationGate,
                rule_id: "gate.pg_check".into(),
                policy_version: "v1".into(),
                evidence_ref: Some("ev://gate".into()),
                resolution: Some("awaiting owner".into()),
                metadata: empty_metadata(),
                now_unix_ms: now_ms + 100,
            },
        ))
        .unwrap()
    else {
        panic!("expected BlockOpened");
    };
    assert_eq!(gate.block_kind, BlockKind::AuthorizationGate);
    assert!(gate.resolved_at_ms.is_none());

    let WorkQueueResponse::WorkItem(Some(a_reloaded)) = store
        .execute(WorkQueueRequest::GetWorkItem {
            work_item_id: a_s2.work_item_id,
        })
        .unwrap()
    else {
        panic!("expected WorkItem");
    };
    assert_eq!(a_reloaded.work_state, WorkState::Stage2Main);

    store
        .execute(WorkQueueRequest::ResolveBlockDecision(
            ResolveBlockDecisionInput {
                decision_id: gate.decision_id,
                resolved_by: "leonardo".into(),
                resolution: Some("approved".into()),
                now_unix_ms: now_ms + 110,
            },
        ))
        .unwrap();

    // Terminal settle atomically writes done + cancelled + settled_at.
    let WorkQueueResponse::Settled(a_done) = store
        .execute(WorkQueueRequest::SettleTerminal(TerminalSettleInput {
            work_item_id: a_s2.work_item_id,
            expected_version: a_s2.version,
            outcome: TerminalOutcome::Cancelled,
            now_unix_ms: now_ms + 120,
        }))
        .unwrap()
    else {
        panic!("expected Settled");
    };
    assert_eq!(a_done.work_state, WorkState::Done);
    assert_eq!(a_done.terminal_outcome, Some(TerminalOutcome::Cancelled));
    assert!(a_done.settled_at_ms.is_some());

    // B is now unlocked because A recorded 'merged'; claiming B advances claim_seq 2 -> 3.
    let WorkQueueResponse::Claimed(Some(claimed_b)) = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:codex".into(),
            lease_token: uuid::Uuid::new_v4(),
            lease_ttl_secs: 300,
            now_unix_ms: now_ms + 130,
            workspace_binding: None,
        }))
        .unwrap()
    else {
        panic!("expected unlocked B to be claimed");
    };
    assert_eq!(claimed_b.item.work_item_id, enq_b.item.work_item_id);
    assert_eq!(claimed_b.dynamic_rank, 1);
    assert_eq!(
        (claimed_b.claim_seq_before, claimed_b.claim_seq_after),
        (2, 3)
    );

    // Enqueue a drive.packet.settle@1 batch at claim_seq = 3 with base_rank = 30
    // (dynamic_rank = 30) and overlapping intra-packet touched_files.
    let WorkQueueResponse::PacketEnqueued(pkt_items) = store
        .execute(WorkQueueRequest::IntakeSettledPacket(
            PacketSettleIntakeInput {
                project_alias: "homelab".into(),
                visibility_boundary: VisibilityBoundary::Internal,
                correlation_id: None,
                policy_digest: None,
                slices: vec![
                    PacketSliceSpec {
                        work_item_id: None,
                        work_key: Some("PG-PKT-1".into()),
                        work_kind: WorkItemKind::Feature,
                        title: "PG Packet Slice 1".into(),
                        base_rank: 30,
                        required_capability: "coding.task.execute".into(),
                        touched_files: vec!["src/pkt_shared.rs".into()],
                        explicit_dependencies: vec![],
                        idempotency_key: Some("pg-pkt-1".into()),
                        metadata: empty_metadata(),
                    },
                    PacketSliceSpec {
                        work_item_id: None,
                        work_key: Some("PG-PKT-2".into()),
                        work_kind: WorkItemKind::Feature,
                        title: "PG Packet Slice 2".into(),
                        base_rank: 1,
                        required_capability: "coding.task.execute".into(),
                        touched_files: vec!["src/pkt_shared.rs".into(), "src/pkt2.rs".into()],
                        explicit_dependencies: vec![],
                        idempotency_key: Some("pg-pkt-2".into()),
                        metadata: empty_metadata(),
                    },
                ],
                now_unix_ms: now_ms + 140,
            },
        ))
        .unwrap()
    else {
        panic!("expected PacketEnqueued");
    };
    assert_eq!(pkt_items.len(), 2);
    assert_eq!(pkt_items[0].item.enqueued_at_claim_seq, 3);
    assert_eq!(
        pkt_items[0].item.intake_kind,
        Some(IntakeKind::DrivePacketSettle)
    );
    assert!(pkt_items[0].auto_dependency_ids.is_empty());
    assert_eq!(pkt_items[1].item.enqueued_at_claim_seq, 3);
    assert_eq!(
        pkt_items[1].auto_dependency_ids,
        vec![pkt_items[0].item.work_item_id]
    );

    // At claim_seq = 3, enq_aged (base_rank 30, enqueued at 0) has dynamic_rank = 30 - (3/3) = 29,
    // beating fresh PKT-1 (dynamic_rank = 30) in pure SQL without any background sweep!
    let WorkQueueResponse::Claimed(Some(claimed_aged)) = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token: uuid::Uuid::new_v4(),
            lease_ttl_secs: 300,
            now_unix_ms: now_ms + 150,
            workspace_binding: None,
        }))
        .unwrap()
    else {
        panic!("expected aged item to win at claim_seq = 3");
    };
    assert_eq!(claimed_aged.item.work_item_id, enq_aged.item.work_item_id);
    assert_eq!(claimed_aged.dynamic_rank, 29);
    assert_eq!(
        (claimed_aged.claim_seq_before, claimed_aged.claim_seq_after),
        (3, 4)
    );

    // 6. Prove FORCE ROW LEVEL SECURITY on forge_kernel.project_claim_sequences
    //    (even table owner forge_agent_owner sees 0 rows without matching GUCs).
    rt.block_on(async {
        let tx = peer.transaction().await.unwrap();
        tx.batch_execute("SET LOCAL ROLE forge_agent_owner;")
            .await
            .unwrap();
        let owner_no_guc: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.project_claim_sequences",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            owner_no_guc, 0,
            "FORCE ROW LEVEL SECURITY must hide rows from forge_agent_owner without GUCs"
        );
        tx.execute(
            "SELECT set_config('forge.kernel_owner', 'owner-b', true), \
                    set_config('forge.kernel_boundary', 'internal', true)",
            &[],
        )
        .await
        .unwrap();
        let wrong_owner: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.project_claim_sequences",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(wrong_owner, 0, "cross-owner RLS isolation failed");
        tx.execute(
            "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                    set_config('forge.kernel_boundary', 'external', true)",
            &[],
        )
        .await
        .unwrap();
        let wrong_boundary: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.project_claim_sequences",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(wrong_boundary, 0, "external boundary RLS isolation failed");
        tx.commit().await.unwrap();
    });
}

/// Offline M0091 SQL contract verifier proving migration 0091 registration,
/// `project_claim_sequences`, additive `work_items` columns, partial claimable index,
/// GIN `touched_files` index, ENABLE + FORCE ROW LEVEL SECURITY, owner+visibility_boundary
/// RLS policy, and explicit PUBLIC + muse_events + homelab_mcp revokes.
fn verify_m0091_sql_contract(
    m0091_sql: &str,
    apply_sql: &str,
    grant_runner_sql: &str,
    verify_sql: &str,
    verify_m0091_sql: &str,
) -> Result<(), String> {
    let compact: String = m0091_sql.split_whitespace().collect::<Vec<_>>().join(" ");

    // 1. Registered at head = 91 in apply.sql, grant-runner.sql, verify.sql, verify-work-queue-claiming.sql.
    if !apply_sql.contains("\\ir migrations/0091_work_queue_claiming.sql")
        || !apply_sql.contains("(91,'work_queue_claiming')")
    {
        return Err("apply.sql must register migration 91 (work_queue_claiming)".into());
    }
    if !grant_runner_sql.contains("version=91 AND name='work_queue_claiming'") {
        return Err("grant-runner.sql must guard M0091 grants on version=91".into());
    }
    if !verify_sql.contains("\\ir verify-work-queue-claiming.sql") {
        return Err("verify.sql must include verify-work-queue-claiming.sql".into());
    }
    if !verify_m0091_sql.contains("version = 91 AND name = 'work_queue_claiming'") {
        return Err("verify-work-queue-claiming.sql must check version 91".into());
    }
    if !verify_m0091_sql.contains("c.relrowsecurity")
        || !verify_m0091_sql.contains("c.relforcerowsecurity")
    {
        return Err(
            "verify-work-queue-claiming.sql must prove BOTH relrowsecurity and relforcerowsecurity"
                .into(),
        );
    }

    // 2. project_claim_sequences table & claim_seq column.
    if !compact.contains("CREATE TABLE forge_kernel.project_claim_sequences (") {
        return Err("missing CREATE TABLE forge_kernel.project_claim_sequences".into());
    }
    if !compact.contains("claim_seq bigint NOT NULL DEFAULT 0") {
        return Err(
            "project_claim_sequences must define claim_seq bigint NOT NULL DEFAULT 0".into(),
        );
    }

    // 3. Required additive columns on forge_kernel.work_items.
    for col_needle in [
        "ADD COLUMN base_rank integer NOT NULL DEFAULT 100",
        "ADD COLUMN enqueued_at_claim_seq bigint NOT NULL DEFAULT 0",
        "ADD COLUMN required_capability text NOT NULL DEFAULT 'coding.task.execute'",
        "ADD COLUMN claimed_by text",
        "ADD COLUMN claimed_at timestamptz",
        "ADD COLUMN lease_token uuid",
        "ADD COLUMN lease_expires_at timestamptz",
        "ADD COLUMN touched_files text[] NOT NULL DEFAULT ARRAY[]::text[]",
        "ADD COLUMN intake_kind text",
        "ADD COLUMN idempotency_key text",
        "ADD COLUMN version bigint NOT NULL DEFAULT 1",
    ] {
        if !compact.contains(col_needle) {
            return Err(format!("missing additive work_items column: {col_needle}"));
        }
    }

    // 4. Partial claimable index on queued state + GIN index on touched_files.
    if !compact.contains("CREATE INDEX work_items_queued_claimable_idx ON forge_kernel.work_items")
        || !compact.contains("WHERE work_state = 'queued';")
    {
        return Err(
            "missing partial claimable index work_items_queued_claimable_idx WHERE work_state = 'queued'"
                .into(),
        );
    }
    if !compact.contains(
        "CREATE INDEX work_items_touched_files_gin_idx ON forge_kernel.work_items USING gin (touched_files)",
    ) {
        return Err("missing GIN index work_items_touched_files_gin_idx on touched_files".into());
    }

    // 5. M59 ACL & RLS GUARD: ENABLE + FORCE ROW LEVEL SECURITY + owner/visibility_boundary policy
    //    + explicit REVOKE ALL from PUBLIC, muse_events, homelab_mcp.
    if !compact
        .contains("ALTER TABLE forge_kernel.project_claim_sequences ENABLE ROW LEVEL SECURITY;")
    {
        return Err(
            "missing ENABLE ROW LEVEL SECURITY on forge_kernel.project_claim_sequences".into(),
        );
    }
    if !compact
        .contains("ALTER TABLE forge_kernel.project_claim_sequences FORCE ROW LEVEL SECURITY;")
    {
        return Err(
            "missing FORCE ROW LEVEL SECURITY on forge_kernel.project_claim_sequences".into(),
        );
    }
    if !compact.contains(
        "CREATE POLICY project_claim_sequences_boundary_isolation ON forge_kernel.project_claim_sequences",
    ) || !compact.contains("forge.kernel_owner")
        || !compact.contains("forge.kernel_boundary")
        || !compact.contains("visibility_boundary = 'external'")
    {
        return Err(
            "missing owner + visibility_boundary RLS policy on forge_kernel.project_claim_sequences"
                .into(),
        );
    }
    if !compact.contains("REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM PUBLIC;") {
        return Err(
            "missing explicit REVOKE ALL FROM PUBLIC on forge_kernel.project_claim_sequences"
                .into(),
        );
    }
    if !compact.contains("ARRAY['muse_events', 'homelab_mcp']")
        || !compact.contains("REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM %I")
    {
        return Err("missing explicit REVOKE ALL for muse_events and homelab_mcp in 0091".into());
    }

    Ok(())
}

#[test]
fn migration_0091_offline_rollout_contract_and_fail_first_mutations() {
    let dir = sql_dir();
    let m0091 =
        std::fs::read_to_string(dir.join("migrations/0091_work_queue_claiming.sql")).unwrap();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let grant_runner = std::fs::read_to_string(dir.join("management/grant-runner.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();
    let verify_m0091 =
        std::fs::read_to_string(dir.join("management/verify-work-queue-claiming.sql")).unwrap();

    // Positive: actual checked-in M0091 satisfies every invariant.
    verify_m0091_sql_contract(&m0091, &apply, &grant_runner, &verify, &verify_m0091)
        .expect("checked-in M0091 must satisfy full rollout contract");

    // Negative / fail-first proofs: stripping any required invariant MUST fail.
    let no_force_rls = m0091.replace(
        "ALTER TABLE forge_kernel.project_claim_sequences FORCE ROW LEVEL SECURITY;",
        "",
    );
    assert!(verify_m0091_sql_contract(
        &no_force_rls,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("FORCE ROW LEVEL SECURITY"));

    let no_enable_rls = m0091.replace(
        "ALTER TABLE forge_kernel.project_claim_sequences ENABLE ROW LEVEL SECURITY;",
        "",
    );
    assert!(verify_m0091_sql_contract(
        &no_enable_rls,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("ENABLE ROW LEVEL SECURITY"));

    let no_public_revoke = m0091.replace(
        "REVOKE ALL ON TABLE forge_kernel.project_claim_sequences FROM PUBLIC;",
        "",
    );
    assert!(verify_m0091_sql_contract(
        &no_public_revoke,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("REVOKE ALL FROM PUBLIC"));

    let no_optional_readers =
        m0091.replace("ARRAY['muse_events', 'homelab_mcp']", "ARRAY[]::text[]");
    assert!(verify_m0091_sql_contract(
        &no_optional_readers,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("muse_events and homelab_mcp"));

    let no_partial_idx = m0091.replace("WHERE work_state = 'queued';", ";");
    assert!(verify_m0091_sql_contract(
        &no_partial_idx,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("work_items_queued_claimable_idx"));

    let no_touched_files = m0091.replace(
        "ADD COLUMN touched_files text[] NOT NULL DEFAULT ARRAY[]::text[]",
        "ADD COLUMN files text[] NOT NULL DEFAULT ARRAY[]::text[]",
    );
    assert!(verify_m0091_sql_contract(
        &no_touched_files,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0091
    )
    .unwrap_err()
    .contains("touched_files"));
}

fn verify_m0092_sql_contract(
    m0092_sql: &str,
    apply_sql: &str,
    grant_runner_sql: &str,
    verify_sql: &str,
    verify_m0092_sql: &str,
) -> Result<(), String> {
    let compact: String = m0092_sql.split_whitespace().collect::<Vec<_>>().join(" ");

    let pos_91 = apply_sql
        .find("\\ir migrations/0091_work_queue_claiming.sql")
        .ok_or("missing 0091 in apply.sql")?;
    let pos_92 = apply_sql
        .find("\\ir migrations/0092_stage1_evidence_authority.sql")
        .ok_or("apply.sql must register migration 92 (stage1_evidence_authority)")?;
    if pos_92 <= pos_91 || !apply_sql.contains("(92,'stage1_evidence_authority')") {
        return Err("apply.sql must register migration 92 strictly after 91".into());
    }
    if !grant_runner_sql.contains("version=92 AND name='stage1_evidence_authority'") {
        return Err("grant-runner.sql must guard M0092 grants on version=92".into());
    }
    if !verify_sql.contains("\\ir verify-stage1-evidence-authority.sql") {
        return Err("verify.sql must include verify-stage1-evidence-authority.sql".into());
    }
    if !verify_m0092_sql.contains("version = 92 AND name = 'stage1_evidence_authority'")
        || !verify_m0092_sql.contains("c.relrowsecurity")
        || !verify_m0092_sql.contains("c.relforcerowsecurity")
    {
        return Err(
            "verify-stage1-evidence-authority.sql must enforce M0092 version and FORCE RLS".into(),
        );
    }

    if !compact.contains("SET LOCAL ROLE forge_agent_owner;") {
        return Err("0092 must execute under SET LOCAL ROLE forge_agent_owner".into());
    }

    for tbl in [
        "principal_session_bindings",
        "stage1_evidence_tx_proofs",
        "stage1_evidence_attestations",
    ] {
        if !compact.contains(&format!("CREATE TABLE forge_kernel.{tbl} (")) {
            return Err(format!("missing CREATE TABLE forge_kernel.{tbl}"));
        }
        if !compact.contains(&format!(
            "ALTER TABLE forge_kernel.{tbl} OWNER TO forge_agent_owner;"
        )) {
            return Err(format!("missing OWNER TO forge_agent_owner on {tbl}"));
        }
        if !compact.contains(&format!(
            "ALTER TABLE forge_kernel.{tbl} ENABLE ROW LEVEL SECURITY;"
        )) {
            return Err(format!("missing ENABLE ROW LEVEL SECURITY on {tbl}"));
        }
        if !compact.contains(&format!(
            "ALTER TABLE forge_kernel.{tbl} FORCE ROW LEVEL SECURITY;"
        )) {
            return Err(format!("missing FORCE ROW LEVEL SECURITY on {tbl}"));
        }
        if !compact.contains(&format!(
            "CREATE POLICY {tbl}_boundary_isolation ON forge_kernel.{tbl}"
        )) {
            return Err(format!("missing boundary RLS policy on {tbl}"));
        }
    }

    if !compact.contains("REVOKE ALL ON TABLE forge_kernel.principal_session_bindings, forge_kernel.stage1_evidence_tx_proofs, forge_kernel.stage1_evidence_attestations FROM PUBLIC;") {
        return Err("missing REVOKE ALL FROM PUBLIC on M0092 tables".into());
    }
    if !compact.contains("CREATE POLICY sub_events_stage1_evidence_authority ON forge_kernel.sub_events AS RESTRICTIVE FOR INSERT") {
        return Err("missing restrictive sub_events_stage1_evidence_authority policy".into());
    }
    if !compact.contains("CREATE FUNCTION forge_kernel.append_stage1_evidence(")
        || !compact.contains("WHERE psb.db_role = session_user")
        || !compact.contains("p_claimed_actor IS DISTINCT FROM v_binding.principal_id")
        || !compact.contains("fp.policy_kind = 'stage1_feature_merge'")
    {
        return Err("append_stage1_evidence must bind session_user, check claimed actor, and verify frozen_policies".into());
    }
    if !compact.contains("CREATE FUNCTION forge_kernel.resolve_stage1_evidence(")
        || !compact
            .contains("CREATE FUNCTION forge_kernel.resolve_stage1_evidence_for_orchestration(")
    {
        return Err("missing guardian-side resolve_stage1_evidence SQL API".into());
    }

    // Guard against PostgreSQL RE_DUP_MAX (255) regex quantifier failures.
    if m0092_sql.contains("{1,512}") {
        return Err("0092 must not use regex quantifier {1,512} (> PG RE_DUP_MAX 255)".into());
    }

    Ok(())
}

#[test]
fn migration_0092_offline_rollout_contract_and_fail_first_mutations() {
    let dir = sql_dir();
    let m0092 =
        std::fs::read_to_string(dir.join("migrations/0092_stage1_evidence_authority.sql")).unwrap();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let grant_runner = std::fs::read_to_string(dir.join("management/grant-runner.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();
    let verify_m0092 =
        std::fs::read_to_string(dir.join("management/verify-stage1-evidence-authority.sql"))
            .unwrap();

    verify_m0092_sql_contract(&m0092, &apply, &grant_runner, &verify, &verify_m0092)
        .expect("checked-in M0092 must satisfy full rollout contract");

    let no_force = m0092.replace(
        "ALTER TABLE forge_kernel.stage1_evidence_attestations FORCE ROW LEVEL SECURITY;",
        "",
    );
    assert!(
        verify_m0092_sql_contract(&no_force, &apply, &grant_runner, &verify, &verify_m0092)
            .unwrap_err()
            .contains("FORCE ROW LEVEL SECURITY")
    );

    let no_session_bind = m0092.replace("WHERE psb.db_role = session_user", "WHERE true");
    assert!(verify_m0092_sql_contract(
        &no_session_bind,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0092
    )
    .unwrap_err()
    .contains("session_user"));

    let no_restrictive = m0092.replace("AS RESTRICTIVE", "");
    assert!(verify_m0092_sql_contract(
        &no_restrictive,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0092
    )
    .unwrap_err()
    .contains("sub_events_stage1_evidence_authority"));
}

/// Offline M0094 SQL rollout contract & fail-first verifier.
fn verify_m0094_sql_contract(
    m0094_sql: &str,
    apply_sql: &str,
    grant_runner_sql: &str,
    verify_sql: &str,
    verify_m0094_sql: &str,
) -> Result<(), String> {
    let compact: String = m0094_sql.split_whitespace().collect::<Vec<_>>().join(" ");

    let pos_92 = apply_sql
        .find("\\ir migrations/0092_stage1_evidence_authority.sql")
        .ok_or("missing 0092 in apply.sql")?;
    let pos_94 = apply_sql
        .find("\\ir migrations/0094_claim_workspace_order_binding.sql")
        .ok_or("missing 0094 in apply.sql")?;
    if pos_94 <= pos_92 {
        return Err("0094 must appear after 0092 in apply.sql".into());
    }
    if !apply_sql.contains("VALUES(94,'claim_workspace_order_binding')") {
        return Err("apply.sql must record version 94 claim_workspace_order_binding".into());
    }
    if !grant_runner_sql.contains("version=94 AND name='claim_workspace_order_binding'") {
        return Err("grant-runner.sql must guard M0094 grants on version=94".into());
    }
    if !verify_sql.contains("\\ir verify-claim-workspace-order-binding.sql") {
        return Err("verify.sql must include verify-claim-workspace-order-binding.sql".into());
    }
    if !verify_m0094_sql.contains("version = 94 AND name = 'claim_workspace_order_binding'")
        || !verify_m0094_sql.contains("c.relrowsecurity")
        || !verify_m0094_sql.contains("c.relforcerowsecurity")
    {
        return Err(
            "verify-claim-workspace-order-binding.sql must enforce M0094 version and FORCE RLS"
                .into(),
        );
    }

    if !compact.contains("SET LOCAL ROLE forge_agent_owner;") {
        return Err("0094 must execute under SET LOCAL ROLE forge_agent_owner".into());
    }
    for required in [
        "CREATE TABLE forge_kernel.work_claim_workspace_bindings (",
        "ALTER TABLE forge_kernel.work_claim_workspace_bindings OWNER TO forge_agent_owner;",
        "CONSTRAINT work_claim_workspace_bindings_work_item_fkey FOREIGN KEY (work_item_id, owner_id, project_alias) REFERENCES forge_kernel.work_items (work_item_id, owner_id, project_alias)",
        "CONSTRAINT work_claim_workspace_bindings_order_lease_uidx UNIQUE (workspace_order_lease)",
        "CONSTRAINT work_claim_workspace_bindings_writer_job_uid_uidx UNIQUE (writer_job_uid)",
        "CREATE TRIGGER work_claim_workspace_bindings_immutable_guard BEFORE UPDATE OR DELETE OR TRUNCATE ON forge_kernel.work_claim_workspace_bindings",
        "ALTER TABLE forge_kernel.work_claim_workspace_bindings ENABLE ROW LEVEL SECURITY;",
        "ALTER TABLE forge_kernel.work_claim_workspace_bindings FORCE ROW LEVEL SECURITY;",
        "CREATE POLICY work_claim_workspace_bindings_boundary_isolation ON forge_kernel.work_claim_workspace_bindings",
        "REVOKE ALL ON TABLE forge_kernel.work_claim_workspace_bindings FROM PUBLIC;",
        "REVOKE ALL ON FUNCTION forge_kernel._reject_work_claim_workspace_bindings_mutation() FROM PUBLIC;",
        "ARRAY['muse_events', 'homelab_mcp']",
        "GRANT SELECT, INSERT ON TABLE forge_kernel.work_claim_workspace_bindings TO forge_agent, forge_coding_worker, forge_coding_reconciler, forge_pg_proxy;",
        "GRANT SELECT ON TABLE forge_kernel.work_claim_workspace_bindings TO forge_event_relay;",
    ] {
        if !compact.contains(required) {
            return Err(format!("M0094 missing required DDL clause: {required}"));
        }
    }
    if compact.contains(
        "GRANT SELECT, INSERT, UPDATE ON TABLE forge_kernel.work_claim_workspace_bindings",
    ) {
        return Err(
            "M0094 must not grant UPDATE on immutable work_claim_workspace_bindings".into(),
        );
    }
    if m0094_sql.contains("{1,512}") {
        return Err("0094 must not use regex quantifier {1,512} (> PG RE_DUP_MAX 255)".into());
    }

    Ok(())
}

#[test]
fn migration_0094_offline_rollout_contract_and_fail_first_mutations() {
    let dir = sql_dir();
    let m0094 =
        std::fs::read_to_string(dir.join("migrations/0094_claim_workspace_order_binding.sql"))
            .unwrap();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let grant_runner = std::fs::read_to_string(dir.join("management/grant-runner.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();
    let verify_m0094 =
        std::fs::read_to_string(dir.join("management/verify-claim-workspace-order-binding.sql"))
            .unwrap();

    verify_m0094_sql_contract(&m0094, &apply, &grant_runner, &verify, &verify_m0094)
        .expect("checked-in M0094 must satisfy full rollout contract");

    let no_force = m0094.replace(
        "ALTER TABLE forge_kernel.work_claim_workspace_bindings FORCE ROW LEVEL SECURITY;",
        "",
    );
    assert!(
        verify_m0094_sql_contract(&no_force, &apply, &grant_runner, &verify, &verify_m0094)
            .unwrap_err()
            .contains("FORCE ROW LEVEL SECURITY")
    );

    let no_immut = m0094.replace(
        "CREATE TRIGGER work_claim_workspace_bindings_immutable_guard",
        "-- dropped",
    );
    assert!(
        verify_m0094_sql_contract(&no_immut, &apply, &grant_runner, &verify, &verify_m0094)
            .unwrap_err()
            .contains("work_claim_workspace_bindings_immutable_guard")
    );

    let no_public_revoke = m0094.replace(
        "REVOKE ALL ON TABLE forge_kernel.work_claim_workspace_bindings FROM PUBLIC;",
        "",
    );
    assert!(verify_m0094_sql_contract(
        &no_public_revoke,
        &apply,
        &grant_runner,
        &verify,
        &verify_m0094
    )
    .unwrap_err()
    .contains("REVOKE ALL"));
}

#[test]
fn migration_0094_claim_binding_survives_stage_advance_and_joins_workspace_order_and_job_uid() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start_provisioned().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut peer = rt.block_on(cluster.connect("postgres")).unwrap();
    let sql_dir = sql_dir();

    // 1. Seed a disposable PG16 cluster strictly through 0092 (pre-0094) with optional reader roles.
    let apply_raw = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let m94_marker =
        "SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version=94)";
    let pre_m94_prefix = apply_raw
        .split_once(m94_marker)
        .expect("migration 94 marker in apply.sql")
        .0;
    let abs_mig = format!("\\i {}/migrations/", sql_dir.display());
    let apply_pre_m94 = format!(
        "{}\nCOMMIT;\n",
        pre_m94_prefix.replace("\\ir migrations/", &abs_mig)
    );
    let apply_pre_m94_path = cluster.root.join("apply-up-to-m92.sql");
    std::fs::write(&apply_pre_m94_path, apply_pre_m94).unwrap();

    rt.block_on(async {
        peer.batch_execute(
            "CREATE ROLE muse_events LOGIN NOINHERIT; \
             CREATE ROLE homelab_mcp LOGIN NOINHERIT;",
        )
        .await
        .unwrap();
    });

    run_cluster_psql(
        &cluster,
        "postgres",
        &[
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            apply_pre_m94_path.to_string_lossy().into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
            "-f".to_string(),
            sql_dir
                .join("management/grant-muse-read-access.sql")
                .to_string_lossy()
                .into_owned(),
        ],
    );

    let pre_missing: bool = rt.block_on(async {
        peer.query_one(
            "SELECT to_regclass('forge_kernel.work_claim_workspace_bindings') IS NULL",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert!(pre_missing);

    // 2. Apply 0094 + verify.sql twice idempotently.
    cluster.preflight_migrations().unwrap();
    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    // 3. Enroll worker principal + capability grant and seed a real workspace_job_orders row
    //    with a bound writer Job UID and Pod UID.
    let workspace_order_lease = uuid::Uuid::new_v4();
    let writer_job_uid = uuid::Uuid::new_v4();
    let writer_pod_uid = uuid::Uuid::new_v4();
    let claim_lease_token = uuid::Uuid::new_v4();

    rt.block_on(async {
        let tx = peer.transaction().await.unwrap();
        tx.batch_execute(
            "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                    set_config('forge.kernel_boundary', 'internal', true);",
        )
        .await
        .unwrap();
        tx.execute(
            "INSERT INTO forge_kernel.principals (principal_id, owner_id, principal_kind, visibility_boundary) \
             VALUES ('forge_coding_worker:agy', 'owner-a', 'worker', 'internal')",
            &[],
        )
        .await
        .unwrap();
        tx.execute(
            "INSERT INTO forge_kernel.capability_grants \
             (grant_id, owner_id, project_alias, principal_id, capability, visibility_boundary) \
             VALUES ('00000000-0000-0000-0000-000000000941', 'owner-a', 'homelab', 'forge_coding_worker:agy', 'coding.task.execute', 'internal')",
            &[],
        )
        .await
        .unwrap();
        tx.execute(
            "INSERT INTO forge_agent.workspace_sync \
             (owner_id, project_alias, agent, namespace, claim, state) \
             VALUES ('owner-a', 'homelab', 'agy', 'cicd', 'forge-agy-proxy-smoke-workspace', '{}'::jsonb)",
            &[],
        )
        .await
        .unwrap();
        tx.execute(
            "INSERT INTO forge_agent.workspace_job_orders \
             (lease, owner_id, project_alias, agent, intent, job_uid, pod_uid) \
             VALUES ($1, 'owner-a', 'homelab', 'agy', '{\"kind\":\"Sync\"}'::jsonb, $2, $3)",
            &[&workspace_order_lease, &writer_job_uid, &writer_pod_uid],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    });

    // 4. Enqueue and claim as forge_coding_worker with the workspace binding riding the claim tx.
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("owner-a")
    };
    let store = PgWorkQueueStore::new(worker_cfg.clone(), VisibilityBoundary::Internal);
    let now_ms = 1_797_100_000_000i64;

    let WorkQueueResponse::Enqueued(enq) = store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q13C-BIND-1".into()),
            work_kind: WorkItemKind::Feature,
            title: "Bound work item".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/rust/runtime/forge-work/src/work_queue/types.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q13c-bind-1".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms,
        }))
        .unwrap()
    else {
        panic!("expected Enqueued");
    };

    let WorkQueueResponse::Claimed(Some(claimed)) = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token: claim_lease_token,
            lease_ttl_secs: 600,
            now_unix_ms: now_ms + 1_000,
            workspace_binding: Some(ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease,
                correlation_id: None,
                writer_job_uid: Some(writer_job_uid),
            }),
        }))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed.item.work_item_id, enq.item.work_item_id);
    assert_eq!(claimed.item.lease_token, Some(claim_lease_token));
    let binding = claimed
        .workspace_binding
        .expect("claim transaction must persist and return workspace binding");
    assert_eq!(binding.claim_id, claim_lease_token);
    assert_eq!(binding.workspace_order_lease, workspace_order_lease);
    assert_eq!(binding.writer_job_uid, Some(writer_job_uid));

    // 5. Stage advance clears lease_token and lease_expires_at on work_items.
    let tree = "d".repeat(40);
    let WorkQueueResponse::Advanced(stage1_item) = store
        .execute(WorkQueueRequest::AdvanceStage(AdvanceStageInput {
            work_item_id: claimed.item.work_item_id,
            expected_version: claimed.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree),
            candidate_commit_oid: None,
            now_unix_ms: now_ms + 5_000,
        }))
        .unwrap()
    else {
        panic!("expected Advanced");
    };
    assert_eq!(stage1_item.work_state, WorkState::Stage1Verify);
    assert_eq!(
        stage1_item.lease_token, None,
        "stage advance must clear lease_token"
    );
    assert_eq!(
        stage1_item.lease_expires_at_ms, None,
        "stage advance must clear lease_expires_at"
    );

    // 6. After lease release, the binding row still resolves through PgWorkQueueStore AND
    //    joins claim -> work_items -> workspace_job_orders -> writer Job UID in live SQL!
    assert_eq!(
        store
            .execute(WorkQueueRequest::GetClaimWorkspaceBinding {
                claim_id: claim_lease_token
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(Some(binding.clone()))
    );
    assert_eq!(
        store
            .execute(WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
                workspace_order_lease
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(Some(binding.clone()))
    );
    assert_eq!(
        store
            .execute(WorkQueueRequest::FindClaimBindingByWriterJobUid { writer_job_uid })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(Some(binding.clone()))
    );
    assert_eq!(
        store
            .execute(WorkQueueRequest::ListClaimWorkspaceBindings {
                work_item_id: enq.item.work_item_id
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBindings(vec![binding])
    );

    rt.block_on(async {
        let tx = peer.transaction().await.unwrap();
        tx.batch_execute(
            "SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                    set_config('forge.kernel_boundary', 'internal', true);",
        )
        .await
        .unwrap();
        let joined = tx
            .query_one(
                "SELECT wi.work_item_id, wi.work_state, wi.lease_token, \
                        b.claim_id, b.workspace_order_lease, b.writer_job_uid, \
                        o.lease, o.job_uid \
                   FROM forge_kernel.work_claim_workspace_bindings b \
                   JOIN forge_kernel.work_items wi \
                     ON wi.work_item_id = b.work_item_id \
                    AND wi.owner_id = b.owner_id \
                    AND wi.project_alias = b.project_alias \
                   JOIN forge_agent.workspace_job_orders o \
                     ON o.lease = b.workspace_order_lease \
                    AND o.job_uid = b.writer_job_uid \
                  WHERE b.claim_id = $1",
                &[&claim_lease_token],
            )
            .await
            .unwrap();
        assert_eq!(joined.get::<_, uuid::Uuid>(0), enq.item.work_item_id);
        assert_eq!(joined.get::<_, String>(1), "stage1_verify");
        assert_eq!(joined.get::<_, Option<uuid::Uuid>>(2), None);
        assert_eq!(joined.get::<_, uuid::Uuid>(3), claim_lease_token);
        assert_eq!(joined.get::<_, uuid::Uuid>(4), workspace_order_lease);
        assert_eq!(joined.get::<_, uuid::Uuid>(5), writer_job_uid);
        assert_eq!(joined.get::<_, uuid::Uuid>(6), workspace_order_lease);
        assert_eq!(joined.get::<_, uuid::Uuid>(7), writer_job_uid);
        tx.rollback().await.unwrap();
    });

    // 7. Immutability guard: UPDATE and DELETE are forbidden even as table owner.
    rt.block_on(async {
        for stmt in [
            "UPDATE forge_kernel.work_claim_workspace_bindings SET claimed_by = 'forge_coding_worker:agy'",
            "DELETE FROM forge_kernel.work_claim_workspace_bindings",
        ] {
            let tx = peer.transaction().await.unwrap();
            tx.batch_execute(
                "SET LOCAL ROLE forge_agent_owner; \
                 SELECT set_config('forge.kernel_owner', 'owner-a', true), \
                        set_config('forge.kernel_boundary', 'internal', true);",
            )
            .await
            .unwrap();
            let err = tx.execute(stmt, &[]).await.unwrap_err();
            assert_eq!(
                err.code(),
                Some(&tokio_postgres::error::SqlState::INSUFFICIENT_PRIVILEGE),
                "immutable binding must reject `{stmt}` with 42501"
            );
            tx.rollback().await.unwrap();
        }
    });

    // 8. Duplicate workspace_order_lease in a second claim fails with Conflict and rolls back atomically.
    let WorkQueueResponse::Enqueued(enq2) = store
        .execute(WorkQueueRequest::EnqueueBacklog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q13C-BIND-2".into()),
            work_kind: WorkItemKind::Feature,
            title: "Second work item".into(),
            base_rank: 20,
            required_capability: "coding.task.execute".into(),
            touched_files: vec![],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q13c-bind-2".into()),
            metadata: empty_metadata(),
            now_unix_ms: now_ms + 6_000,
        }))
        .unwrap()
    else {
        panic!("expected Enqueued");
    };
    let seq_before = match store
        .execute(WorkQueueRequest::CurrentClaimSeq {
            project_alias: "homelab".into(),
        })
        .unwrap()
    {
        WorkQueueResponse::ClaimSeq(s) => s,
        _ => panic!("expected ClaimSeq"),
    };
    let dup_err = store
        .execute(WorkQueueRequest::ClaimNext(ClaimWorkInput {
            project_alias: "homelab".into(),
            principal_id: "forge_coding_worker:agy".into(),
            lease_token: uuid::Uuid::new_v4(),
            lease_ttl_secs: 600,
            now_unix_ms: now_ms + 7_000,
            workspace_binding: Some(ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease,
                correlation_id: None,
                writer_job_uid: Some(uuid::Uuid::new_v4()),
            }),
        }))
        .unwrap_err();
    assert!(matches!(dup_err, WorkQueueError::Conflict(_)));

    let WorkQueueResponse::WorkItem(Some(enq2_after)) = store
        .execute(WorkQueueRequest::GetWorkItem {
            work_item_id: enq2.item.work_item_id,
        })
        .unwrap()
    else {
        panic!("expected WorkItem");
    };
    assert_eq!(enq2_after.work_state, WorkState::Queued);
    assert_eq!(
        store
            .execute(WorkQueueRequest::CurrentClaimSeq {
                project_alias: "homelab".into(),
            })
            .unwrap(),
        WorkQueueResponse::ClaimSeq(seq_before)
    );

    // 9. FORCE ROW LEVEL SECURITY hides rows without matching GUCs even from forge_agent_owner,
    //    and external boundary cannot observe internal bindings.
    let external_store = PgWorkQueueStore::new(worker_cfg, VisibilityBoundary::External);
    assert_eq!(
        external_store
            .execute(WorkQueueRequest::GetClaimWorkspaceBinding {
                claim_id: claim_lease_token
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(None)
    );
    rt.block_on(async {
        let tx = peer.transaction().await.unwrap();
        tx.batch_execute("SET LOCAL ROLE forge_agent_owner;")
            .await
            .unwrap();
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM forge_kernel.work_claim_workspace_bindings",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            count, 0,
            "FORCE RLS must hide bindings from forge_agent_owner without GUCs"
        );
        tx.rollback().await.unwrap();
    });
}

/// Offline M0099 SQL rollout & role-boundary contract verifier.
fn verify_m0099_sql_contract(
    m0099_sql: &str,
    apply_sql: &str,
    verify_sql: &str,
) -> Result<(), String> {
    let compact: String = m0099_sql.split_whitespace().collect::<Vec<_>>().join(" ");
    let pos_98 = apply_sql
        .find("\\ir migrations/0098_atomic_workspace_claim.sql")
        .ok_or("apply.sql must register migration 98 before 99")?;
    let pos_99 = apply_sql
        .find("\\ir migrations/0099_workspace_stage1_evidence_observer.sql")
        .ok_or("apply.sql must register migration 99 (workspace_stage1_evidence_observer)")?;
    if pos_99 <= pos_98 || !apply_sql.contains("(99,'workspace_stage1_evidence_observer')") {
        return Err("apply.sql must register migration 99 strictly after migration 98".into());
    }
    if !verify_sql.contains("version = 99 AND name = 'workspace_stage1_evidence_observer'")
        || !verify_sql.contains(
            "forge_kernel.observe_active_workspace_stage1_evidence(text,text,text,uuid,text)",
        )
    {
        return Err("verify.sql must enforce M0099 observer lookup contract".into());
    }
    if !compact.contains("SET LOCAL ROLE forge_agent_owner;") {
        return Err("0099 must execute under SET LOCAL ROLE forge_agent_owner".into());
    }
    if !compact.contains("CREATE FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(")
        || !compact.contains("STABLE SECURITY DEFINER SET search_path = pg_catalog, pg_temp")
        || !compact.contains("IF session_user <> 'forge_agent'")
    {
        return Err("0099 must define STABLE SECURITY DEFINER lookup locked to forge_agent".into());
    }
    if !compact.contains(
        "REVOKE ALL ON FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text) FROM PUBLIC;",
    ) || !compact.contains(
        "GRANT EXECUTE ON FUNCTION forge_kernel.observe_active_workspace_stage1_evidence(text, text, text, uuid, text) TO forge_agent;",
    ) {
        return Err("0099 must REVOKE ALL FROM PUBLIC and GRANT EXECUTE solely to forge_agent".into());
    }
    if compact.to_ascii_uppercase().contains("GRANT SELECT") {
        return Err("0099 must NOT add any raw GRANT SELECT on tables".into());
    }
    for required in [
        "b.superseded_at IS NULL",
        "b.writer_job_uid IS NOT NULL",
        "wi.work_state = 'in_progress'",
        "wi.terminal_outcome IS NULL",
        "wi.lease_token = b.claim_id",
        "wi.lease_expires_at > pg_catalog.clock_timestamp()",
        "i.input_state = 'bundle_ready'",
        "att.candidate_tree_sha = (i.checkout ->> 'candidate_tree')",
        "att.policy_digest = spb.policy_digest",
        "pg_catalog.encode(pg_catalog.sha256(a.body), 'hex') = att.artifact_sha256",
    ] {
        if !compact.contains(required) {
            return Err(format!(
                "0099 missing required active-claim/attestation predicate: {required}"
            ));
        }
    }
    Ok(())
}

#[test]
fn migration_0099_offline_rollout_contract_and_fail_first_mutations() {
    let dir = sql_dir();
    let m0099 =
        std::fs::read_to_string(dir.join("migrations/0099_workspace_stage1_evidence_observer.sql"))
            .unwrap();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();

    verify_m0099_sql_contract(&m0099, &apply, &verify)
        .expect("checked-in M0099 must satisfy full rollout and role-boundary contract");

    let with_raw_select = format!(
        "{m0099}\nGRANT SELECT ON forge_kernel.stage1_evidence_attestations TO forge_agent;"
    );
    assert!(verify_m0099_sql_contract(&with_raw_select, &apply, &verify)
        .unwrap_err()
        .contains("GRANT SELECT"));

    let no_search_path = m0099.replace("SET search_path = pg_catalog, pg_temp", "");
    assert!(verify_m0099_sql_contract(&no_search_path, &apply, &verify)
        .unwrap_err()
        .contains("SECURITY DEFINER"));

    let no_active_claim = m0099.replace("AND b.superseded_at IS NULL", "");
    assert!(verify_m0099_sql_contract(&no_active_claim, &apply, &verify)
        .unwrap_err()
        .contains("b.superseded_at IS NULL"));
}
