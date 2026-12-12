//! Protected-main migration checks against the standard socket-only PostgreSQL 16 fixture.
#![cfg(feature = "test-support")]
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use std::sync::Barrier;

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
                    bool_or(version=89 AND name='workspace_publish_candidate_binding') \
             FROM forge_agent.schema_migrations",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), row.get::<_, i64>(1));
        assert!(!row.get::<_, bool>(2), "separately gated proxy cutover ran");
        assert!(row.get::<_, i32>(3) >= 89);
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
        let policies = peer.query(
            "SELECT c.relname::text, c.relrowsecurity, p.polqual IS NOT NULL, p.polwithcheck IS NOT NULL \
             FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid \
             WHERE p.polrelid IN ('forge_kernel.branch_anchors'::regclass, 'forge_kernel.branch_defects'::regclass, 'forge_kernel.workspace_publish_receipts'::regclass) \
             ORDER BY c.relname",
            &[],
        ).await.unwrap();
        let names: Vec<String> = policies.iter().map(|policy| {
            assert!(policy.get::<_, bool>(1));
            assert!(policy.get::<_, bool>(2));
            assert!(policy.get::<_, bool>(3));
            policy.get(0)
        }).collect();
        assert_eq!(
            names,
            ["branch_anchors", "branch_defects", "workspace_publish_receipts"]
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
    //    correctness and re-run idempotency.
    cluster.apply_and_verify().unwrap();
    cluster.apply_and_verify().unwrap();

    let check_sql = concat!(
        "SELECT (SELECT max(version) FROM forge_agent.schema_migrations) >= 89, ",
        "to_regclass('forge_agent.jenkins_events') IS NULL, ",
        "to_regclass('forge_agent.mail_threads') IS NULL, ",
        "to_regclass('forge_kernel.orchestrations') IS NOT NULL, ",
        "has_table_privilege('forge_agent', 'forge_agent.workspace_sync', 'INSERT'), ",
        "has_column_privilege(",
        "'forge_agent', 'forge_agent.workspace_sync', 'state', 'UPDATE'), ",
        "NOT has_table_privilege(",
        "'muse_events', 'forge_agent.jetstream_outbox', 'SELECT'), ",
        "has_table_privilege('muse_events', 'forge_agent.coding_tasks', 'SELECT')",
    );
    rt.block_on(async {
        let row = peer.query_one(check_sql, &[]).await.unwrap();
        for idx in 0..8 {
            assert!(
                row.get::<_, bool>(idx),
                "live cutover invariant {idx} failed"
            );
        }
    });
}
