//! Durable admission of the manifest and release-ready wakeup in one kernel write.

use crate::event_delivery::{
    DeliveryEvent, DeliveryKind, ReleaseBundleIdentity, DELIVERY_SCHEMA_VERSION,
};
use crate::kernel::{
    ArtifactBlob, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    OutboxWakeup, StartOrchestrationCommand, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const DESTINATION: &str = "release.bundle.publish";
pub const PRINCIPAL: &str = "forge_release_publisher";
pub const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;
const NAMESPACE: Uuid = Uuid::from_u128(0x993a24d6_9b18_4200_b777_4e10314d43bf);

type Store = dyn IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
    + Send
    + Sync;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishInput {
    event: Bundle,
    manifest_json: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    event_id: String,
    version: String,
    promotion_seq: u64,
    commit: String,
    abi_epoch: u32,
    manifest_sha256: String,
    roles: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    promotion_seq: u64,
    commit: String,
    roles: BTreeMap<String, Vec<String>>,
    artifacts: BTreeMap<String, String>,
}

/// Idempotently bind one immutable manifest and its broker event to the release.
pub fn publish(
    store: &Store,
    owner: &str,
    request_id: &str,
    input: PublishInput,
    now_unix_ms: i64,
) -> Result<Uuid, KernelError> {
    let invalid = || KernelError::Validation("invalid release bundle publication".into());
    let bundle = input.event;
    let manifest: Manifest = serde_json::from_str(&input.manifest_json).map_err(|_| invalid())?;
    let artifact = ArtifactBlob::from_bytes(
        "application/vnd.forge.release-manifest+json",
        input.manifest_json.into_bytes(),
    )?;
    if request_id != bundle.event_id
        || request_id != format!("release-ready-{}", bundle.version)
        || artifact.sha256 != bundle.manifest_sha256
        || manifest.version != bundle.version
        || manifest.promotion_seq != bundle.promotion_seq
        || manifest.commit != bundle.commit
        || manifest.roles != bundle.roles
        || !manifest.artifacts.contains_key("abi/abi.json")
        || manifest.roles.values().any(|files| {
            files.is_empty()
                || files
                    .iter()
                    .any(|path| !manifest.artifacts.contains_key(path))
        })
    {
        return Err(invalid());
    }
    let correlation_id = Uuid::new_v5(&NAMESPACE, format!("{owner}/{}", bundle.version).as_bytes());
    let event_id = Uuid::new_v5(&correlation_id, b"release.bundle.publish@1");
    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::ReleaseBundlePublished(ReleaseBundleIdentity {
            version: bundle.version.clone(),
            promotion_seq: bundle.promotion_seq,
            commit: bundle.commit.clone(),
            abi_epoch: bundle.abi_epoch,
            manifest_sha256: bundle.manifest_sha256.clone(),
            roles: bundle.roles.into_keys().collect(),
        }),
    };
    let payload = delivery.to_payload().map_err(|_| invalid())?;
    let response = store.execute(KernelStoreRequest::Start {
        command: StartOrchestrationCommand {
            correlation_id,
            parent_correlation_id: None,
            sub_event_id: event_id,
            owner_id: owner.into(),
            project_alias: "homelab".into(),
            lifecycle_kind: LifecycleKind::ReleasePromotion,
            visibility_boundary: VisibilityBoundary::Internal,
            initial_stage: "bundle_published".into(),
            initial_queue: None,
            policy_digest: None,
            overview: json!({"version":bundle.version,"abi_epoch":bundle.abi_epoch}),
            node_name: "release.bundle.published".into(),
            actor_id: PRINCIPAL.into(),
            idempotency_key: request_id.into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(artifact.sha256.clone()),
            title: format!("Published release {}", bundle.version),
            base_revision: Some(bundle.commit),
            metadata: BTreeMap::from([("abi_epoch".into(), bundle.abi_epoch.to_string())]),
        },
        artifact: Some(artifact),
        wakeup: Some(OutboxWakeup {
            stream_name: delivery.stream().into(),
            subject: delivery.subject(),
            payload: serde_json::from_slice(&payload).map_err(|_| invalid())?,
        }),
        now_unix_ms,
    })?;
    match response {
        KernelStoreResponse::Committed(committed)
            if committed.event.artifact_sha256.as_deref() == Some(&bundle.manifest_sha256)
                && committed.event.sub_event_id == event_id =>
        {
            Ok(event_id)
        }
        KernelStoreResponse::Committed(_) => Err(KernelError::Conflict(
            "release identity already committed with different artifacts".into(),
        )),
        _ => Err(KernelError::Store(
            "missing release publication commit".into(),
        )),
    }
}
