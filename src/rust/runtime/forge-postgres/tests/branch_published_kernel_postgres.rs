//! PostgreSQL 16 integration test for Slice 3 `branch.published` kernel outbox commit,
//! cross-feed `(ref_name, after_oid)` deduplication, and `PgKernelOutbox` relay drain
//! under `0083`/`0084` RLS and role ACLs.

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::record_branch_published_pg;
use forge_postgres::{PgConfig, PgKernelOutbox, PgKernelStore};
use forge_work::branch_publish::{
    BranchPublishRecordInput, SOURCE_GITHUB_OBSERVER, SOURCE_WORKSPACE_PUBLISH,
};
use forge_work::event_delivery::{
    BranchPublishedEvent, DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
    GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_STREAM,
};
use forge_work::kernel::VisibilityBoundary;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct SpyGuardianPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for SpyGuardianPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self.0.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream: GUARDIAN_STREAM.into(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

#[test]
fn branch_published_commits_to_pg16_kernel_outbox_deduplicates_and_relays() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let agent_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let relay_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mission-control")
    };

    let store = PgKernelStore::new(agent_pg, VisibilityBoundary::Internal);
    let before = "1".repeat(40);
    let after = "2".repeat(40);

    let first = record_branch_published_pg(
        &store,
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: before.clone(),
            after_oid: after.clone(),
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
            actor_id: "forge-ws-agy".into(),
            tree_sha: Some("3".repeat(40)),
            verification_digest: Some("4".repeat(64)),
            delivery_id: None,
        },
        1_796_950_000_000,
    )
    .unwrap();
    assert!(!first.replayed);
    assert_eq!(first.stream_name, GUARDIAN_STREAM);
    assert_eq!(first.subject, GUARDIAN_MAIN_EVALUATE_SUBJECT);

    // Observer echo for same (ref_name, after_oid) deduplicates cleanly in PG16.
    let echo = record_branch_published_pg(
        &store,
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: "0".repeat(40),
            after_oid: after.clone(),
            source: SOURCE_GITHUB_OBSERVER.into(),
            agent: Some("agy".into()),
            actor_id: "forge_github_observer".into(),
            tree_sha: None,
            verification_digest: None,
            delivery_id: Some("etag-pg16-1".into()),
        },
        1_796_950_003_000,
    )
    .unwrap();
    assert!(echo.replayed);
    assert_eq!(echo.correlation_id, first.correlation_id);
    assert_eq!(echo.sub_event_id, first.sub_event_id);

    let spy = SpyGuardianPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);

    let delivered = spy.0.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].event_id, first.sub_event_id);
    assert_eq!(
        delivered[0].kind,
        DeliveryKind::BranchPublished(BranchPublishedEvent {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: before,
            after_oid: after,
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
        })
    );
}
