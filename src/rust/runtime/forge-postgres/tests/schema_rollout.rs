//! Protected-main migration checks against the standard socket-only PostgreSQL 16 fixture,
//! plus offline M0090 SDLC/FEBOK rollout contract & fail-first mutation guards.
#![cfg(feature = "test-support")]
use forge_postgres::pg_fixture::{pg16_available, sql_dir, DisposablePostgresCluster};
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
                    bool_or(version=90 AND name='sdlc_febok_kernel') \
             FROM forge_agent.schema_migrations",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), row.get::<_, i64>(1));
        assert!(!row.get::<_, bool>(2), "separately gated proxy cutover ran");
        assert!(row.get::<_, i32>(3) >= 90);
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
        let policies = peer
            .query(
                "SELECT c.relname::text, c.relrowsecurity, p.polqual IS NOT NULL, p.polwithcheck IS NOT NULL \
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
                     'forge_kernel.comprehension_manifests'::regclass \
                 ) \
                 ORDER BY c.relname",
                &[],
            )
            .await
            .unwrap();
        let names: Vec<String> = policies
            .iter()
            .map(|policy| {
                assert!(policy.get::<_, bool>(1));
                assert!(policy.get::<_, bool>(2));
                assert!(policy.get::<_, bool>(3));
                policy.get(0)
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
                "requirement_contracts",
                "stage_facts",
                "transition_block_decisions",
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
    //    correctness and re-run idempotency with 0090 as head.
    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    let check_sql = concat!(
        "SELECT (SELECT max(version) FROM forge_agent.schema_migrations) >= 90, ",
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
        "NOT has_table_privilege('public', 'forge_kernel.dora_metrics_v', 'SELECT')",
    );
    rt.block_on(async {
        let row = peer.query_one(check_sql, &[]).await.unwrap();
        for idx in 0..15 {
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
