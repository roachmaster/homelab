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
        let row=peer.query_one("SELECT count(*),count(DISTINCT version),bool_or(version=55),max(version) FROM forge_agent.schema_migrations",&[]).await.unwrap();
        assert_eq!(row.get::<_,i64>(0),row.get::<_,i64>(1));
        assert!(!row.get::<_,bool>(2),"separately gated proxy cutover ran");
        assert!(row.get::<_,i32>(3)>=67);
    });
}
