//! Atomic `branch.published` kernel event and outbox wakeup recorder.
//!
//! Both internal `forge-ws-*` (`FORGE_JOB_ACTION=publish`) settlement and external
//! `git.github.event.ingest@1` observation converge on `record_branch_published`,
//! deduplicating `(owner, repository, ref_name, after_oid)` in one `PgKernelStore`
//! / `MemoryKernelStore` transaction and enqueuing a single `FORGE_GUARDIANS` outbox
//! wakeup for `PgKernelOutbox`.

use crate::event_delivery::{
    BranchPublishedEvent, DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION,
};
use crate::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind, OutboxWakeup,
    StartOrchestrationCommand, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const BRANCH_PUBLISHED_NODE_NAME: &str = "branch.published";
pub const SOURCE_WORKSPACE_PUBLISH: &str = "workspace_publish";
pub const SOURCE_GITHUB_OBSERVER: &str = "github_observer";

const BRANCH_PUBLISH_NAMESPACE: Uuid = Uuid::from_u128(0x3f8c2a19_6e44_4b81_a92c_57d10e4a8f12);

pub type KernelStorePort = dyn IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPublishRecordInput {
    pub project_alias: String,
    pub repository: String,
    pub ref_name: String,
    pub before_oid: String,
    pub after_oid: String,
    pub source: String,
    pub agent: Option<String>,
    pub actor_id: String,
    pub tree_sha: Option<String>,
    pub verification_digest: Option<String>,
    pub delivery_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPublishedReceipt {
    pub correlation_id: Uuid,
    pub sub_event_id: Uuid,
    pub stream_name: String,
    pub subject: String,
    pub replayed: bool,
}

/// Build the exact `KernelStoreRequest::Start` for a `branch.published` event.
pub fn build_branch_published_request(
    owner: &str,
    input: &BranchPublishRecordInput,
    now_unix_ms: i64,
) -> Result<(KernelStoreRequest, Uuid, Uuid, String, String), KernelError> {
    if owner.trim().is_empty() || owner.len() > 128 {
        return Err(KernelError::Validation("invalid kernel owner_id".into()));
    }
    if input.project_alias.trim().is_empty() || input.project_alias.len() > 64 {
        return Err(KernelError::Validation("invalid project_alias".into()));
    }
    if input.actor_id.trim().is_empty() || input.actor_id.len() > 128 {
        return Err(KernelError::Validation("invalid actor_id".into()));
    }
    if let Some(tree) = &input.tree_sha {
        if !hex_len(tree, 40) {
            return Err(KernelError::Validation("invalid tree_sha".into()));
        }
    }
    if let Some(digest) = &input.verification_digest {
        if !hex_len(digest, 64) {
            return Err(KernelError::Validation(
                "invalid verification_digest".into(),
            ));
        }
    }
    let event_body = BranchPublishedEvent {
        repository: input.repository.clone(),
        ref_name: input.ref_name.clone(),
        before_oid: input.before_oid.clone(),
        after_oid: input.after_oid.clone(),
        source: input.source.clone(),
        agent: input.agent.clone(),
    };
    event_body
        .validate()
        .map_err(|e| KernelError::Validation(e.to_string()))?;

    let dedup_key = format!(
        "{owner}\0{}\0{}\0{}",
        input.repository, input.ref_name, input.after_oid
    );
    let correlation_id = Uuid::new_v5(&BRANCH_PUBLISH_NAMESPACE, dedup_key.as_bytes());
    let sub_event_id = Uuid::new_v5(&correlation_id, BRANCH_PUBLISHED_NODE_NAME.as_bytes());

    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: sub_event_id,
        kind: DeliveryKind::BranchPublished(event_body),
    };
    let stream_name = delivery.stream().to_owned();
    let subject = delivery.subject();
    let payload_bytes = delivery
        .to_payload()
        .map_err(|e| KernelError::Validation(e.to_string()))?;
    let payload_json = serde_json::from_slice(&payload_bytes)
        .map_err(|e| KernelError::Validation(e.to_string()))?;

    let idempotency_key = format!("branch.published:{}:{}", input.ref_name, input.after_oid);
    if idempotency_key.len() > 128 {
        return Err(KernelError::Validation(
            "branch.published idempotency_key exceeds 128 bytes".into(),
        ));
    }

    let mut metadata = BTreeMap::from([
        ("repository".into(), input.repository.clone()),
        ("ref_name".into(), input.ref_name.clone()),
        ("before_oid".into(), input.before_oid.clone()),
        ("after_oid".into(), input.after_oid.clone()),
        ("source".into(), input.source.clone()),
    ]);
    if let Some(agent) = &input.agent {
        metadata.insert("agent".into(), agent.clone());
    }
    if let Some(tree) = &input.tree_sha {
        metadata.insert("tree_sha".into(), tree.clone());
    }
    if let Some(digest) = &input.verification_digest {
        metadata.insert("verification_digest".into(), digest.clone());
    }
    if let Some(delivery_id) = &input.delivery_id {
        if !delivery_id.trim().is_empty() && delivery_id.len() <= 128 {
            metadata.insert("delivery_id".into(), delivery_id.clone());
        }
    }

    let request = KernelStoreRequest::Start {
        command: StartOrchestrationCommand {
            correlation_id,
            parent_correlation_id: None,
            sub_event_id,
            owner_id: owner.to_owned(),
            project_alias: input.project_alias.clone(),
            lifecycle_kind: LifecycleKind::CiGate,
            visibility_boundary: VisibilityBoundary::Internal,
            initial_stage: "branch_published".into(),
            initial_queue: None,
            policy_digest: None,
            overview: json!({
                "event": BRANCH_PUBLISHED_NODE_NAME,
                "repository": input.repository,
                "ref_name": input.ref_name,
                "before_oid": input.before_oid,
                "after_oid": input.after_oid,
                "source": input.source,
                "agent": input.agent,
            }),
            node_name: BRANCH_PUBLISHED_NODE_NAME.into(),
            actor_id: input.actor_id.clone(),
            idempotency_key,
            causation_ids: Vec::new(),
            artifact_sha256: None,
            title: format!(
                "Branch published {} @ {}",
                input.ref_name,
                &input.after_oid[..8]
            ),
            base_revision: Some(input.after_oid.clone()),
            metadata,
        },
        artifact: None,
        wakeup: Some(OutboxWakeup {
            stream_name: stream_name.clone(),
            subject: subject.clone(),
            payload: payload_json,
        }),
        now_unix_ms,
    };

    Ok((request, correlation_id, sub_event_id, stream_name, subject))
}

/// Atomically persist `branch.published` into `forge_kernel.{orchestrations,sub_events,outbox}`.
pub fn record_branch_published<S>(
    store: &S,
    owner: &str,
    input: BranchPublishRecordInput,
    now_unix_ms: i64,
) -> Result<BranchPublishedReceipt, KernelError>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
        + ?Sized,
{
    let (request, correlation_id, sub_event_id, stream_name, subject) =
        build_branch_published_request(owner, &input, now_unix_ms)?;
    let response = store.execute(request)?;
    match response {
        KernelStoreResponse::Committed(committed) => {
            if committed.head.correlation_id != correlation_id
                || committed.event.sub_event_id != sub_event_id
                || committed.head.overview["repository"].as_str() != Some(input.repository.as_str())
                || committed.head.overview["ref_name"].as_str() != Some(input.ref_name.as_str())
                || committed.head.overview["after_oid"].as_str() != Some(input.after_oid.as_str())
            {
                return Err(KernelError::Conflict(
                    "branch.published identity collided with different ref state".into(),
                ));
            }
            Ok(BranchPublishedReceipt {
                correlation_id,
                sub_event_id,
                stream_name,
                subject,
                replayed: committed.replayed,
            })
        }
        _ => Err(KernelError::Store(
            "unexpected kernel store response for branch.published".into(),
        )),
    }
}

fn hex_len(value: &str, expected_len: usize) -> bool {
    value.len() == expected_len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_delivery::{
        DeliveryError, OutboxRelay, PublishReceipt, GUARDIAN_MAIN_EVALUATE_SUBJECT,
        GUARDIAN_RC_EVALUATE_SUBJECT, GUARDIAN_RELEASE_EVALUATE_SUBJECT, GUARDIAN_STREAM,
        RELEASE_OBSERVED_SUBJECT,
    };
    use crate::kernel::{KernelOutboxAdapter, MemoryKernelStore};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct SpyBroker(Arc<Mutex<Vec<DeliveryEvent>>>);

    impl IoClient for SpyBroker {
        type Request = DeliveryEvent;
        type Response = PublishReceipt;
        type Error = DeliveryError;

        fn execute(&self, request: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
            let mut guard = self.0.lock().unwrap();
            guard.push(request);
            Ok(PublishReceipt {
                stream: GUARDIAN_STREAM.into(),
                sequence: u64::try_from(guard.len()).unwrap(),
            })
        }
    }

    #[test]
    fn branch_published_commits_to_kernel_outbox_relays_once_and_deduplicates_observer_echo() {
        let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
        let first = record_branch_published(
            &store,
            "mission-control",
            BranchPublishRecordInput {
                project_alias: "homelab".into(),
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: "1".repeat(40),
                after_oid: "2".repeat(40),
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

        // External GitHub observer echo of the exact same (ref_name, after_oid) deduplicates.
        let echo = record_branch_published(
            &store,
            "mission-control",
            BranchPublishRecordInput {
                project_alias: "homelab".into(),
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: "0".repeat(40),
                after_oid: "2".repeat(40),
                source: SOURCE_GITHUB_OBSERVER.into(),
                agent: Some("agy".into()),
                actor_id: "forge_github_observer".into(),
                tree_sha: None,
                verification_digest: None,
                delivery_id: Some("etag-delivery-1".into()),
            },
            1_796_950_003_000,
        )
        .unwrap();
        assert!(echo.replayed);
        assert_eq!(echo.correlation_id, first.correlation_id);
        assert_eq!(echo.sub_event_id, first.sub_event_id);

        // Drain through KernelOutboxAdapter + OutboxRelay: exactly ONE outbox row was enqueued.
        let outbox = KernelOutboxAdapter::new(store.clone());
        let broker = SpyBroker::default();
        let relay = OutboxRelay::new(outbox, broker.clone());
        assert_eq!(relay.run_once(16).unwrap(), 1);
        assert_eq!(relay.run_once(16).unwrap(), 0);

        let delivered = broker.0.lock().unwrap();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].event_id, first.sub_event_id);
        assert_eq!(delivered[0].stream(), GUARDIAN_STREAM);
        assert_eq!(delivered[0].subject(), GUARDIAN_MAIN_EVALUATE_SUBJECT);
        assert_eq!(
            delivered[0].kind,
            DeliveryKind::BranchPublished(BranchPublishedEvent {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: "1".repeat(40),
                after_oid: "2".repeat(40),
                source: SOURCE_WORKSPACE_PUBLISH.into(),
                agent: Some("agy".into()),
            })
        );
    }

    #[test]
    fn branch_published_enforces_workspace_scope_and_routes_upper_tiers() {
        let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);

        // Workspace publish targeting main or another agent's branch is rejected.
        for (ref_name, agent) in [
            ("refs/heads/main", None),
            ("refs/heads/rc", Some("agy".into())),
            ("refs/heads/feature/codex", Some("agy".into())),
        ] {
            let err = record_branch_published(
                &store,
                "mission-control",
                BranchPublishRecordInput {
                    project_alias: "homelab".into(),
                    repository: "roachmaster/homelab".into(),
                    ref_name: ref_name.into(),
                    before_oid: "1".repeat(40),
                    after_oid: "2".repeat(40),
                    source: SOURCE_WORKSPACE_PUBLISH.into(),
                    agent,
                    actor_id: "forge-ws-agy".into(),
                    tree_sha: None,
                    verification_digest: None,
                    delivery_id: None,
                },
                1_796_950_000_000,
            )
            .unwrap_err();
            assert!(matches!(err, KernelError::Validation(_)), "{err}");
        }

        // Observer events route by published source ref: rc is evaluated
        // by the release tier; release is recorded/echoed, never evaluated.
        for (ref_name, expected_subject) in [
            ("refs/heads/rc", GUARDIAN_RELEASE_EVALUATE_SUBJECT),
            ("refs/heads/release", RELEASE_OBSERVED_SUBJECT),
        ] {
            let receipt = record_branch_published(
                &store,
                "mission-control",
                BranchPublishRecordInput {
                    project_alias: "homelab".into(),
                    repository: "roachmaster/homelab".into(),
                    ref_name: ref_name.into(),
                    before_oid: "a".repeat(40),
                    after_oid: "b".repeat(40),
                    source: SOURCE_GITHUB_OBSERVER.into(),
                    agent: None,
                    actor_id: "forge_github_observer".into(),
                    tree_sha: None,
                    verification_digest: None,
                    delivery_id: None,
                },
                1_796_950_000_000,
            )
            .unwrap();
            assert_eq!(receipt.subject, expected_subject);
        }
    }
}
