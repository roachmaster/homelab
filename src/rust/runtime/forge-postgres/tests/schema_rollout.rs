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
                    bool_or(version=85 AND name='fsm_kernel_artifact_boundary_rls') \
             FROM forge_agent.schema_migrations",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), row.get::<_, i64>(1));
        assert!(!row.get::<_, bool>(2), "separately gated proxy cutover ran");
        assert!(row.get::<_, i32>(3) >= 85);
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
        surviving_count, 66,
        "fresh full migration chain must leave the 66 surviving forge_agent base tables"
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
