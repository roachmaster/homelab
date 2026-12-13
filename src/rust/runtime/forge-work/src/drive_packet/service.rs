//! Admitted Drive packet orchestration service backed by `KernelStoreRequest` (`PgKernelStore`
//! in production, `MemoryKernelStore` in offline tests).

use super::reaper::DrivePacketReapReport;
use super::settlement_types::{
    DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketDispatchOutcome,
    DrivePacketSettleInput, DrivePacketSettled,
};
use super::types::{
    DrivePacketAccepted, DrivePacketCommand, DrivePacketError, DrivePacketManifest,
    DrivePacketNotifyInput, DrivePacketRoute, DRIVE_PACKET_MEDIA_TYPE, MAC_DRIVE_INGEST_PROFILE,
    MAC_DRIVE_INGEST_QUEUE, MAC_DRIVE_INGEST_SUBJECT,
};
use crate::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION, TASK_STREAM};
use crate::kernel::{
    ArtifactBlob, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    OutboxWakeup, StartOrchestrationCommand, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MAX_TRACKED_LEASES: usize = 1024;

/// Fixed UUIDv5 namespace isolating Drive packet correlation and sub-event identities.
pub(crate) const DRIVE_PACKET_NAMESPACE: Uuid = Uuid::from_bytes([
    0x6a, 0x41, 0xd8, 0x92, 0x5c, 0x1e, 0x4b, 0x73, 0x9f, 0x24, 0x3b, 0x87, 0xc0, 0x55, 0xe1, 0x19,
]);

/// Object-safe port consumed by the runner's `/forge/v1/dispatch` router and worker clients.
pub trait DrivePacketDispatchPort: Send + Sync {
    /// Admit a `drive.packet.notify` command (Slice A compatibility surface).
    fn dispatch(
        &self,
        route: DrivePacketRoute,
        correlation: &str,
        command: DrivePacketCommand,
    ) -> Result<DrivePacketAccepted, DrivePacketError>;

    /// Dispatch any `DrivePacketRoute` (`Notify`, `Claim`, or `Settle`).
    fn dispatch_route(
        &self,
        route: DrivePacketRoute,
        correlation: &str,
        command: DrivePacketCommand,
    ) -> Result<DrivePacketDispatchOutcome, DrivePacketError> {
        match (route, command) {
            (DrivePacketRoute::Notify, cmd @ DrivePacketCommand::Notify(_)) => self
                .dispatch(route, correlation, cmd)
                .map(DrivePacketDispatchOutcome::Notified),
            (DrivePacketRoute::Claim, DrivePacketCommand::Claim(input)) => {
                if input.request_id != correlation {
                    return Err(DrivePacketError::invalid(
                        "command request_id disagrees with Forge-Request-Id",
                    ));
                }
                let request_id = input.request_id.clone();
                let disposition = self.claim(input)?;
                Ok(DrivePacketDispatchOutcome::Claimed {
                    request_id,
                    disposition,
                })
            }
            (DrivePacketRoute::Settle, DrivePacketCommand::Settle(input)) => {
                if input.request_id != correlation {
                    return Err(DrivePacketError::invalid(
                        "command request_id disagrees with Forge-Request-Id",
                    ));
                }
                self.settle(input).map(DrivePacketDispatchOutcome::Settled)
            }
            _ => Err(DrivePacketError::invalid(
                "command variant disagrees with selected DrivePacketRoute",
            )),
        }
    }

    /// Durably claim a `mac.drive.ingest` orchestration and load its verified manifest.
    fn claim(
        &self,
        _input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        Err(DrivePacketError::Unavailable(
            "drive packet claim is not supported by this dispatch port".into(),
        ))
    }

    /// Settle a leased `mac.drive.ingest` orchestration and enqueue `FORGE_WORKSPACES` on `main`.
    fn settle(
        &self,
        _input: DrivePacketSettleInput,
    ) -> Result<DrivePacketSettled, DrivePacketError> {
        Err(DrivePacketError::Unavailable(
            "drive packet settle is not supported by this dispatch port".into(),
        ))
    }

    /// Reap at most `max_reap` expired leases among orchestrations tracked by this service.
    fn reap_tracked_expired_leases(
        &self,
        _max_reap: usize,
    ) -> Result<DrivePacketReapReport, DrivePacketError> {
        Err(DrivePacketError::Unavailable(
            "drive packet lease reaping is not supported by this dispatch port".into(),
        ))
    }
}

/// Capability service committing orchestration head, sub-events, immutable manifest/receipt
/// artifacts, and JetStream outbox wakeups in atomic `KernelStoreRequest` transactions.
pub struct DrivePacketService<S> {
    pub(crate) owner_id: String,
    pub(crate) allowed_projects: BTreeSet<String>,
    pub(crate) store: S,
    pub(crate) clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub(crate) tracked_leases: Mutex<BTreeSet<Uuid>>,
}

impl<S> DrivePacketService<S> {
    pub fn new(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        store: S,
    ) -> Result<Self, DrivePacketError> {
        Self::with_clock(owner_id, allowed_projects, store, Arc::new(system_unix_ms))
    }

    pub fn with_clock(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        store: S,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self, DrivePacketError> {
        let owner_id = owner_id.into();
        if owner_id.trim().is_empty() || owner_id.len() > 128 {
            return Err(DrivePacketError::invalid(
                "owner_id must be 1..=128 non-blank bytes",
            ));
        }
        if allowed_projects.is_empty() {
            return Err(DrivePacketError::invalid(
                "allowed_projects must contain at least one project alias",
            ));
        }
        Ok(Self {
            owner_id,
            allowed_projects,
            store,
            clock_ms,
            tracked_leases: Mutex::new(BTreeSet::new()),
        })
    }

    pub(crate) fn track_lease(&self, correlation_id: Uuid) {
        if let Ok(mut guard) = self.tracked_leases.lock() {
            if !guard.contains(&correlation_id) && guard.len() >= MAX_TRACKED_LEASES {
                let _ = guard.pop_first();
            }
            guard.insert(correlation_id);
        }
    }

    pub(crate) fn untrack_lease(&self, correlation_id: Uuid) {
        if let Ok(mut guard) = self.tracked_leases.lock() {
            guard.remove(&correlation_id);
        }
    }

    pub(crate) fn tracked_lease_snapshot(&self) -> Vec<Uuid> {
        self.tracked_leases
            .lock()
            .map(|guard| guard.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn store(&self) -> &S {
        &self.store
    }
}

impl<S> DrivePacketDispatchPort for DrivePacketService<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
        + Send
        + Sync,
{
    fn dispatch(
        &self,
        route: DrivePacketRoute,
        correlation: &str,
        command: DrivePacketCommand,
    ) -> Result<DrivePacketAccepted, DrivePacketError> {
        match (route, command) {
            (DrivePacketRoute::Notify, DrivePacketCommand::Notify(raw)) => {
                if raw.request_id != correlation {
                    return Err(DrivePacketError::invalid(
                        "command request_id disagrees with Forge-Request-Id",
                    ));
                }
                let input = raw.normalize_and_validate()?;
                self.admit_notify(input)
            }
            _ => Err(DrivePacketError::invalid(
                "dispatch() accepts only DrivePacketRoute::Notify; use dispatch_route()",
            )),
        }
    }

    fn claim(
        &self,
        input: DrivePacketClaimInput,
    ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
        let input = input.normalize_and_validate()?;
        self.admit_claim(input)
    }

    fn settle(
        &self,
        input: DrivePacketSettleInput,
    ) -> Result<DrivePacketSettled, DrivePacketError> {
        let input = input.normalize_and_validate()?;
        self.admit_settle(input)
    }

    fn reap_tracked_expired_leases(
        &self,
        max_reap: usize,
    ) -> Result<DrivePacketReapReport, DrivePacketError> {
        DrivePacketService::reap_tracked_expired_leases(self, max_reap)
    }
}

impl<S> DrivePacketService<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>,
{
    fn admit_notify(
        &self,
        input: DrivePacketNotifyInput,
    ) -> Result<DrivePacketAccepted, DrivePacketError> {
        if !self.allowed_projects.contains(&input.project_alias) {
            return Err(DrivePacketError::rejected(
                403,
                "project_not_allowed",
                format!("project `{}` is not allowed", input.project_alias),
            ));
        }

        let correlation_id = derive_uuid(
            "orchestration",
            &self.owner_id,
            &input.project_alias,
            &input.idempotency_key,
        );
        let sub_event_id = derive_uuid(
            "sub_event_1",
            &self.owner_id,
            &input.project_alias,
            &input.idempotency_key,
        );

        let manifest = DrivePacketManifest {
            schema_version: 1,
            owner_id: self.owner_id.clone(),
            project_alias: input.project_alias.clone(),
            packet_kind: input.packet_kind,
            drive_folder_path: input.drive_folder_path.clone(),
            drive_folder_id: input.drive_folder_id.clone(),
            patch_file_name: input.patch_file_name.clone(),
            bundle_file_name: input.bundle_file_name.clone(),
            manifest_file_name: input.manifest_file_name.clone(),
            packet_sha256: input.packet_sha256.clone(),
            base_revision: input.base_revision.clone(),
            target_branch: input.target_branch.clone(),
            summary: input.summary.clone(),
        };
        let manifest_bytes = manifest.to_json_bytes()?;
        let artifact = ArtifactBlob::from_bytes(DRIVE_PACKET_MEDIA_TYPE, manifest_bytes)
            .map_err(map_kernel_error)?;
        let manifest_sha256 = artifact.sha256.clone();

        let wakeup = build_dispatch_wakeup(sub_event_id, correlation_id)?;

        let initial_stage = input.packet_kind.initial_stage().to_string();
        let overview = build_overview(&input, &manifest_sha256);
        let metadata = build_metadata(&input, &manifest_sha256);

        let start_cmd = StartOrchestrationCommand {
            correlation_id,
            parent_correlation_id: None,
            sub_event_id,
            owner_id: self.owner_id.clone(),
            project_alias: input.project_alias.clone(),
            lifecycle_kind: LifecycleKind::ReleasePromotion,
            visibility_boundary: VisibilityBoundary::External,
            initial_stage: initial_stage.clone(),
            initial_queue: Some(MAC_DRIVE_INGEST_QUEUE.to_string()),
            policy_digest: None,
            overview,
            node_name: "drive.packet_notified".to_string(),
            actor_id: "mcp.drive_packet".to_string(),
            idempotency_key: input.idempotency_key,
            causation_ids: Vec::new(),
            artifact_sha256: Some(manifest_sha256.clone()),
            title: input.summary,
            base_revision: input.base_revision,
            metadata,
        };

        let now_unix_ms = (self.clock_ms)();
        let response = self
            .store
            .execute(KernelStoreRequest::Start {
                command: start_cmd,
                artifact: Some(artifact),
                wakeup: Some(wakeup),
                now_unix_ms,
            })
            .map_err(map_kernel_error)?;
        let KernelStoreResponse::Committed(committed) = response else {
            return Err(DrivePacketError::Unavailable(
                "unexpected kernel store response variant".into(),
            ));
        };

        if committed.event.artifact_sha256.as_deref() != Some(manifest_sha256.as_str()) {
            return Err(DrivePacketError::rejected(
                409,
                "idempotency_conflict",
                "idempotency_key is already committed for a different drive packet manifest",
            ));
        }

        Ok(DrivePacketAccepted {
            request_id: input.request_id,
            correlation_id: committed.head.correlation_id,
            sub_event_id: committed.event.sub_event_id,
            project_alias: input.project_alias,
            packet_kind: input.packet_kind,
            current_stage: initial_stage,
            assigned_queue: MAC_DRIVE_INGEST_QUEUE.to_string(),
            manifest_sha256,
            status: "queued",
            sequence: 1,
            replayed: committed.replayed,
        })
    }
}

pub(crate) fn build_dispatch_wakeup(
    sub_event_id: Uuid,
    correlation_id: Uuid,
) -> Result<OutboxWakeup, DrivePacketError> {
    let delivery_event = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: sub_event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id: correlation_id,
            profile: MAC_DRIVE_INGEST_PROFILE.to_string(),
        },
    };
    let wakeup_bytes = delivery_event
        .to_payload()
        .map_err(|e| DrivePacketError::invalid(e.to_string()))?;
    let wakeup_json: Value = serde_json::from_slice(&wakeup_bytes)
        .map_err(|e| DrivePacketError::invalid(e.to_string()))?;
    Ok(OutboxWakeup {
        stream_name: TASK_STREAM.to_string(),
        subject: MAC_DRIVE_INGEST_SUBJECT.to_string(),
        payload: wakeup_json,
    })
}

pub(crate) fn derive_uuid(scope: &str, owner: &str, subject: &str, idempotency_key: &str) -> Uuid {
    let material = format!("{scope}\0{owner}\0{subject}\0{idempotency_key}");
    Uuid::new_v5(&DRIVE_PACKET_NAMESPACE, material.as_bytes())
}

fn build_overview(input: &DrivePacketNotifyInput, manifest_sha256: &str) -> Value {
    json!({
        "packet_kind": input.packet_kind.as_str(),
        "drive_folder_path": input.drive_folder_path,
        "drive_folder_id": input.drive_folder_id,
        "patch_file_name": input.patch_file_name,
        "bundle_file_name": input.bundle_file_name,
        "manifest_file_name": input.manifest_file_name,
        "packet_sha256": input.packet_sha256,
        "target_branch": input.target_branch,
        "manifest_sha256": manifest_sha256,
    })
}

fn build_metadata(
    input: &DrivePacketNotifyInput,
    manifest_sha256: &str,
) -> BTreeMap<String, String> {
    let mut meta = BTreeMap::from([
        ("packet_kind".into(), input.packet_kind.as_str().into()),
        ("drive_folder_path".into(), input.drive_folder_path.clone()),
        ("packet_sha256".into(), input.packet_sha256.clone()),
        ("manifest_sha256".into(), manifest_sha256.to_string()),
    ]);
    if let Some(branch) = &input.target_branch {
        meta.insert("target_branch".into(), branch.clone());
    }
    if let Some(patch) = &input.patch_file_name {
        meta.insert("patch_file_name".into(), patch.clone());
    }
    if let Some(bundle) = &input.bundle_file_name {
        meta.insert("bundle_file_name".into(), bundle.clone());
    }
    if let Some(doc) = &input.manifest_file_name {
        meta.insert("manifest_file_name".into(), doc.clone());
    }
    meta
}

pub(crate) fn map_kernel_error(error: KernelError) -> DrivePacketError {
    match error {
        KernelError::Validation(msg) | KernelError::PayloadCodec(msg) => {
            DrivePacketError::invalid(msg)
        }
        KernelError::Unauthorized(msg) => DrivePacketError::rejected(403, "denied", msg),
        KernelError::NotFound(msg) => DrivePacketError::rejected(404, "not_found", msg),
        KernelError::Conflict(msg) => DrivePacketError::rejected(409, "conflict", msg),
        KernelError::Store(msg) => DrivePacketError::Unavailable(msg),
    }
}

fn system_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
