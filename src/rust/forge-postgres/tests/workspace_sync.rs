//! Protected-main validation of the owner-scoped workspace ledger on PostgreSQL 16.

#![cfg(feature = "test-support")]

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_postgres::{
    boot::register_workspace_store,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use forge_work_worker::workspace_sync::{
    Acquire, Assignment, RepairStore, SyncScope, SyncStoreRequest, SyncStoreResponse, Target,
};
use std::sync::Barrier;
use uuid::Uuid;

#[test]
fn database_serializes_writers_on_an_assigned_claim() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let config = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "cicd".into(),
        claim: "forge-codex-workspace".into(),
        branch: "feature/codex".into(),
    };
    let store = |assignment: Assignment| {
        let frozen = Registry::new()
            .register(register_workspace_store(config.clone(), assignment, Uuid::new_v4()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        frozen.into_factories().1.create().unwrap()
    };
    let first = store(assignment.clone());
    let second = store(assignment.clone());
    let lease_a = Uuid::new_v4();
    let lease_b = Uuid::new_v4();
    let barrier = Barrier::new(2);
    let (won_a, won_b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            first.acquire_feature(lease_a).unwrap()
        });
        let b = scope.spawn(|| {
            barrier.wait();
            second.acquire_feature(lease_b).unwrap()
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(won_a, won_b);
    let (winner, loser) = if won_a {
        (lease_a, lease_b)
    } else {
        (lease_b, lease_a)
    };
    let revision = "a".repeat(40);
    assert!(first
        .desire(Target {
            sequence: 1,
            revision: revision.clone()
        })
        .unwrap());
    let acquire = || SyncStoreRequest::Acquire(assignment.scope.clone());
    assert!(matches!(
        second.execute(acquire()).unwrap(),
        SyncStoreResponse::Acquired(Acquire::Busy)
    ));
    assert!(!second.release_feature(loser).unwrap());
    assert!(first.release_feature(winner).unwrap());
    let acquired = second.execute(acquire()).unwrap();
    assert!(
        matches!(&acquired, SyncStoreResponse::Acquired(Acquire::Granted(attempt)) if attempt.main_revision == revision)
    );
    assert_eq!(second.execute(acquire()).unwrap(), acquired);
    assert!(matches!(
        first.execute(acquire()).unwrap(),
        SyncStoreResponse::Acquired(Acquire::Busy)
    ));
    assert!(first.acquire_repair().unwrap().is_none());
    let wrong = store(Assignment {
        claim: "different-workspace".into(),
        ..assignment.clone()
    });
    assert!(wrong.execute(acquire()).unwrap_err().contains("stored PVC"));
}
