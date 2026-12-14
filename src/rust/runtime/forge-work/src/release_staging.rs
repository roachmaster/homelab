//! Durable admission for `release.service.restart_request@1` and bounded
//! manifest-verified artifact streaming for `release.artifact.fetch@1`.

use crate::event_delivery::{
    DeliveryEvent, DeliveryKind, ServiceRestartRequestEvent, DELIVERY_SCHEMA_VERSION,
};
use crate::kernel::{
    ArtifactBlob, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    OutboxWakeup, StartOrchestrationCommand, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use uuid::Uuid;

pub const RESTART_REQUEST_DESTINATION: &str = "release.service.restart_request";
pub const RESTART_REQUEST_PRINCIPAL: &str = "forge_service_stager";
pub const MAX_RESTART_REQUEST_BYTES: usize = 16 * 1024;

pub const ARTIFACT_FETCH_DESTINATION: &str = "release.artifact.fetch";
pub const ARTIFACT_FETCH_PRINCIPAL: &str = "forge_mac_node";
pub const MAX_FETCH_REQUEST_BYTES: usize = 4 * 1024;
pub const MAX_FETCH_CHUNK_BYTES: usize = 512 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

const RESTART_NAMESPACE: Uuid = Uuid::from_u128(0x4b77f8de_0c2a_4b47_8a52_310c1fb14291);

type Store = dyn IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRestartRequestInput {
    pub service_role: String,
    pub namespace: String,
    pub deployment: String,
    pub from_version: Option<String>,
    pub target_version: String,
    pub promotion_seq: u64,
    pub abi_epoch: u32,
    pub staged_manifest_sha256: String,
    pub coupled_roles: Vec<Vec<String>>,
}

/// Operations admitted on the scoped release recovery subject.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum RestartRecoveryRequest {
    Enumerate {
        after: Option<Uuid>,
    },
    Claim {
        event_id: Uuid,
        epoch: Option<i64>,
    },
    Transition {
        claim: RestartClaim,
        outcome: RestartRecoveryOutcome,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartRecord {
    pub event_id: Uuid,
    pub epoch: i64,
    pub input: ServiceRestartRequestInput,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartClaim {
    pub event_id: Uuid,
    pub epoch: i64,
    pub token: Uuid,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartRecoveryOutcome {
    Completed,
    Failed,
    Retry,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum RestartRecoveryResponse {
    Records {
        records: Vec<RestartRecord>,
    },
    Claimed {
        claim: RestartClaim,
        input: ServiceRestartRequestInput,
    },
    Unavailable,
    Terminal,
    Transitioned,
    Rejected,
}

/// Canonical idempotency request ID for one `(service_role, target_version)` restart request.
pub fn restart_request_id(service_role: &str, target_version: &str) -> String {
    format!("restart-request-{service_role}-{target_version}")
}

/// Idempotently open/update a `release_promotion` orchestration row and enqueue
/// `forge.orchestrator.restart.<role>` on `FORGE_ORCHESTRATOR` in one transaction.
pub fn request_service_restart(
    store: &Store,
    owner: &str,
    request_id: &str,
    input: ServiceRestartRequestInput,
    now_unix_ms: i64,
) -> Result<Uuid, KernelError> {
    let invalid = || KernelError::Validation("invalid service restart request".into());
    if request_id != restart_request_id(&input.service_role, &input.target_version) {
        return Err(invalid());
    }
    let event_body = ServiceRestartRequestEvent {
        service_role: input.service_role.clone(),
        namespace: input.namespace.clone(),
        deployment: input.deployment.clone(),
        from_version: input.from_version.clone(),
        target_version: input.target_version.clone(),
        promotion_seq: input.promotion_seq,
        abi_epoch: input.abi_epoch,
        staged_manifest_sha256: input.staged_manifest_sha256.clone(),
        coupled_roles: input.coupled_roles.clone(),
    };
    event_body.validate().map_err(|_| invalid())?;
    let artifact_bytes = serde_json::to_vec(&input).map_err(|_| invalid())?;
    let artifact = ArtifactBlob::from_bytes(
        "application/vnd.forge.service-restart-request+json",
        artifact_bytes,
    )?;
    let correlation_id = Uuid::new_v5(
        &RESTART_NAMESPACE,
        format!("{owner}/{}/{}", input.service_role, input.target_version).as_bytes(),
    );
    let event_id = Uuid::new_v5(&correlation_id, b"release.service.restart_request@1");
    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::ServiceRestartRequest(event_body),
    };
    let payload = delivery.to_payload().map_err(|_| invalid())?;
    let mut metadata = BTreeMap::from([
        ("service_role".into(), input.service_role.clone()),
        ("namespace".into(), input.namespace.clone()),
        ("deployment".into(), input.deployment.clone()),
        ("target_version".into(), input.target_version.clone()),
        ("promotion_seq".into(), input.promotion_seq.to_string()),
        ("abi_epoch".into(), input.abi_epoch.to_string()),
        (
            "staged_manifest_sha256".into(),
            input.staged_manifest_sha256.clone(),
        ),
    ]);
    if let Some(prev) = &input.from_version {
        metadata.insert("from_version".into(), prev.clone());
    }
    let response = store.execute(KernelStoreRequest::Start {
        command: StartOrchestrationCommand {
            correlation_id,
            parent_correlation_id: None,
            sub_event_id: event_id,
            owner_id: owner.into(),
            project_alias: "homelab".into(),
            lifecycle_kind: LifecycleKind::ReleasePromotion,
            visibility_boundary: VisibilityBoundary::Internal,
            initial_stage: "restart_requested".into(),
            initial_queue: Some(format!("orchestrator.restart.{}", input.service_role)),
            policy_digest: None,
            overview: json!({
                "service_role": input.service_role,
                "namespace": input.namespace,
                "deployment": input.deployment,
                "from_version": input.from_version,
                "target_version": input.target_version,
                "promotion_seq": input.promotion_seq,
                "abi_epoch": input.abi_epoch,
                "staged_manifest_sha256": input.staged_manifest_sha256,
                "coupled_roles": input.coupled_roles,
            }),
            node_name: "release.service.restart_requested".into(),
            actor_id: RESTART_REQUEST_PRINCIPAL.into(),
            idempotency_key: request_id.into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(artifact.sha256.clone()),
            title: format!(
                "Restart {} to release {}",
                input.service_role, input.target_version
            ),
            base_revision: None,
            metadata,
        },
        artifact: Some(artifact.clone()),
        wakeup: Some(OutboxWakeup {
            stream_name: delivery.stream().into(),
            subject: delivery.subject(),
            payload: serde_json::from_slice(&payload).map_err(|_| invalid())?,
        }),
        now_unix_ms,
    })?;
    match response {
        KernelStoreResponse::Committed(committed)
            if committed.event.artifact_sha256.as_deref() == Some(artifact.sha256.as_str())
                && committed.event.sub_event_id == event_id =>
        {
            Ok(event_id)
        }
        KernelStoreResponse::Committed(_) => Err(KernelError::Conflict(
            "service restart request already committed with different payload".into(),
        )),
        _ => Err(KernelError::Store(
            "missing service restart request commit".into(),
        )),
    }
}

/// Bounded request for `release.artifact.fetch@1` used by cross-node `mac-mini` workloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseArtifactFetchRequest {
    pub version: String,
    pub role: String,
    pub artifact_path: String,
    pub manifest_sha256: String,
    pub offset: u64,
    pub max_bytes: usize,
}

/// Verified bounded chunk returned by `release.artifact.fetch@1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseArtifactFetchChunk {
    pub version: String,
    pub role: String,
    pub artifact_path: String,
    pub manifest_sha256: String,
    pub artifact_sha256: String,
    pub offset: u64,
    pub total_bytes: u64,
    pub eof: bool,
    pub chunk_sha256: String,
    pub data_base64: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactFetchError {
    Invalid(&'static str),
    Forbidden(&'static str),
    NotFound(String),
    Integrity(String),
    Io(String),
}

impl fmt::Display for ArtifactFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg) => write!(f, "invalid artifact fetch request: {msg}"),
            Self::Forbidden(msg) => write!(f, "artifact fetch forbidden: {msg}"),
            Self::NotFound(msg) => write!(f, "release artifact not found: {msg}"),
            Self::Integrity(msg) => write!(f, "release artifact integrity violation: {msg}"),
            Self::Io(msg) => write!(f, "release artifact read failure: {msg}"),
        }
    }
}

impl std::error::Error for ArtifactFetchError {}

/// Bounded range lookup under `/global-release/releases/<version>` (or companion web root).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFileLookup {
    pub version: String,
    pub relative_path: String,
    pub expected_sha256: Option<String>,
    pub offset: u64,
    pub max_bytes: usize,
}

/// Bounded window read from a release file, paired with its total byte length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFileSlice {
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
}

#[derive(Deserialize)]
struct ManifestDocument {
    version: String,
    artifacts: BTreeMap<String, String>,
    roles: BTreeMap<String, Vec<String>>,
}

/// Serve one bounded, manifest-verified artifact chunk for the caller's
/// authenticated role slice without reading or rehashing the whole artifact per chunk.
pub fn serve_artifact_fetch_chunk<R>(
    reader: &R,
    authenticated_role: &str,
    request: &ReleaseArtifactFetchRequest,
) -> Result<ReleaseArtifactFetchChunk, ArtifactFetchError>
where
    R: IoClient<
        Request = ReleaseFileLookup,
        Response = ReleaseFileSlice,
        Error = ArtifactFetchError,
    >,
{
    validate_fetch_request(request)?;
    if !is_dns_label(authenticated_role) || request.role != authenticated_role {
        return Err(ArtifactFetchError::Forbidden(
            "fetch credential is not bound to the requested role",
        ));
    }
    let manifest_slice = reader.execute(ReleaseFileLookup {
        version: request.version.clone(),
        relative_path: "manifest.json".into(),
        expected_sha256: Some(request.manifest_sha256.clone()),
        offset: 0,
        max_bytes: MAX_MANIFEST_BYTES,
    })?;
    if manifest_slice.total_bytes > MAX_MANIFEST_BYTES as u64
        || manifest_slice.bytes.len() as u64 != manifest_slice.total_bytes
    {
        return Err(ArtifactFetchError::Integrity(
            "release manifest exceeds bounded size".into(),
        ));
    }
    let manifest_bytes = manifest_slice.bytes;
    let actual_manifest_sha = sha256_hex(&manifest_bytes);
    if actual_manifest_sha != request.manifest_sha256 {
        return Err(ArtifactFetchError::Integrity(
            "manifest SHA-256 disagrees with requested manifest_sha256".into(),
        ));
    }
    let manifest: ManifestDocument = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| ArtifactFetchError::Integrity("release manifest is malformed".into()))?;
    if manifest.version != request.version {
        return Err(ArtifactFetchError::Integrity(
            "release manifest version mismatch".into(),
        ));
    }
    let role_slice = manifest
        .roles
        .get(&request.role)
        .ok_or(ArtifactFetchError::Invalid(
            "role absent from release manifest",
        ))?;

    let (slice_bytes, total_bytes, artifact_sha256) = if request.artifact_path == "manifest.json" {
        let total = manifest_bytes.len() as u64;
        if request.offset > total {
            return Err(ArtifactFetchError::Invalid(
                "fetch offset exceeds artifact size",
            ));
        }
        let start = usize::try_from(request.offset)
            .map_err(|_| ArtifactFetchError::Invalid("fetch offset overflow"))?;
        let end = start
            .saturating_add(request.max_bytes)
            .min(manifest_bytes.len());
        (
            manifest_bytes[start..end].to_vec(),
            total,
            actual_manifest_sha,
        )
    } else {
        if !role_slice
            .iter()
            .any(|entry| entry == &request.artifact_path)
        {
            return Err(ArtifactFetchError::Invalid(
                "artifact path is outside the requested role slice",
            ));
        }
        let expected_sha = manifest
            .artifacts
            .get(&request.artifact_path)
            .ok_or_else(|| {
                ArtifactFetchError::Integrity("manifest missing digest for role artifact".into())
            })?;
        if !is_hex64(expected_sha) {
            return Err(ArtifactFetchError::Integrity(
                "manifest contains malformed artifact digest".into(),
            ));
        }
        let window = reader.execute(ReleaseFileLookup {
            version: request.version.clone(),
            relative_path: request.artifact_path.clone(),
            expected_sha256: Some(expected_sha.clone()),
            offset: request.offset,
            max_bytes: request.max_bytes,
        })?;
        if request.offset > window.total_bytes {
            return Err(ArtifactFetchError::Invalid(
                "fetch offset exceeds artifact size",
            ));
        }
        if window.bytes.len() > request.max_bytes {
            return Err(ArtifactFetchError::Io(
                "release file reader exceeded requested chunk bound".into(),
            ));
        }
        let end = request
            .offset
            .checked_add(window.bytes.len() as u64)
            .ok_or(ArtifactFetchError::Invalid("fetch offset overflow"))?;
        if end > window.total_bytes {
            return Err(ArtifactFetchError::Io(
                "release file reader exceeded total artifact size".into(),
            ));
        }
        if request.offset < window.total_bytes && window.bytes.is_empty() {
            return Err(ArtifactFetchError::Io(
                "release file reader returned empty non-EOF slice".into(),
            ));
        }
        (window.bytes, window.total_bytes, expected_sha.clone())
    };

    let end = request
        .offset
        .checked_add(slice_bytes.len() as u64)
        .ok_or(ArtifactFetchError::Invalid("fetch offset overflow"))?;
    let eof = end == total_bytes;
    Ok(ReleaseArtifactFetchChunk {
        version: request.version.clone(),
        role: request.role.clone(),
        artifact_path: request.artifact_path.clone(),
        manifest_sha256: request.manifest_sha256.clone(),
        artifact_sha256,
        offset: request.offset,
        total_bytes,
        eof,
        chunk_sha256: sha256_hex(&slice_bytes),
        data_base64: encode_base64(&slice_bytes),
    })
}

fn validate_fetch_request(request: &ReleaseArtifactFetchRequest) -> Result<(), ArtifactFetchError> {
    if !is_valid_version(&request.version) {
        return Err(ArtifactFetchError::Invalid("invalid release version"));
    }
    if !is_dns_label(&request.role) {
        return Err(ArtifactFetchError::Invalid("invalid role identifier"));
    }
    if !is_hex64(&request.manifest_sha256) {
        return Err(ArtifactFetchError::Invalid("invalid manifest_sha256"));
    }
    if request.max_bytes == 0 || request.max_bytes > MAX_FETCH_CHUNK_BYTES {
        return Err(ArtifactFetchError::Invalid(
            "max_bytes outside bounded chunk range",
        ));
    }
    if !is_valid_artifact_path(&request.artifact_path) {
        return Err(ArtifactFetchError::Invalid("invalid artifact path"));
    }
    Ok(())
}

fn is_valid_version(value: &str) -> bool {
    let Some((seq, short_commit)) = value.split_once('-') else {
        return false;
    };
    seq.len() >= 6
        && seq.len() <= 20
        && seq.bytes().all(|b| b.is_ascii_digit())
        && short_commit.len() == 8
        && short_commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_dns_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_artifact_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', '\0'])
        || path
            .split('/')
            .any(|seg| seg.is_empty() || matches!(seg, "." | ".."))
    {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    matches!(
        parts.as_slice(),
        ["manifest.json"]
            | ["abi", "abi.json"]
            | ["bin", _]
            | ["lib", _]
            | ["web", "portal" | "studio", _, ..]
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Stream-hash any `Read` source in bounded 64 KiB blocks without loading the file into memory.
pub fn stream_sha256_hex<R: std::io::Read>(reader: &mut R) -> Result<String, ArtifactFetchError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|err| ArtifactFetchError::Io(err.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard RFC 4648 base64 encoding without optional external crate features.
pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Strict RFC 4648 base64 decoding (rejects whitespace, non-canonical padding, or bad symbols).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, ArtifactFetchError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(ArtifactFetchError::Integrity(
            "base64 payload length must be a multiple of 4".into(),
        ));
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a' + 26)),
            b'0'..=b'9' => Some(u32::from(b - b'0' + 52)),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == bytes.len();
        let a = val(chunk[0]).ok_or_else(|| ArtifactFetchError::Integrity("bad base64".into()))?;
        let b = val(chunk[1]).ok_or_else(|| ArtifactFetchError::Integrity("bad base64".into()))?;
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                if (b & 0x0f) != 0 {
                    return Err(ArtifactFetchError::Integrity(
                        "non-canonical base64 padding".into(),
                    ));
                }
                out.push(((a << 2) | (b >> 4)) as u8);
            }
            (c_byte, b'=') if is_last => {
                let c = val(c_byte)
                    .ok_or_else(|| ArtifactFetchError::Integrity("bad base64".into()))?;
                if (c & 0x03) != 0 {
                    return Err(ArtifactFetchError::Integrity(
                        "non-canonical base64 padding".into(),
                    ));
                }
                out.push(((a << 2) | (b >> 4)) as u8);
                out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
            }
            (c_byte, d_byte) => {
                let c = val(c_byte)
                    .ok_or_else(|| ArtifactFetchError::Integrity("bad base64".into()))?;
                let d = val(d_byte)
                    .ok_or_else(|| ArtifactFetchError::Integrity("bad base64".into()))?;
                out.push(((a << 2) | (b >> 4)) as u8);
                out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
                out.push((((c & 0x03) << 6) | d) as u8);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_delivery::{DeliveryError, OutboxRelay, PublishReceipt, ORCHESTRATOR_STREAM};
    use crate::kernel::{KernelOutboxAdapter, MemoryKernelStore};
    use std::sync::Mutex;

    struct CaptureBroker(Mutex<Vec<DeliveryEvent>>);

    impl IoClient for CaptureBroker {
        type Request = DeliveryEvent;
        type Response = PublishReceipt;
        type Error = DeliveryError;

        fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
            let mut list = self.0.lock().unwrap();
            list.push(event);
            Ok(PublishReceipt {
                stream: ORCHESTRATOR_STREAM.into(),
                sequence: list.len() as u64,
            })
        }
    }

    struct MemoryReleaseReader {
        files: BTreeMap<(String, String), Vec<u8>>,
        verified: Mutex<BTreeMap<(String, String), String>>,
        hash_passes: std::sync::atomic::AtomicUsize,
        max_window_returned: std::sync::atomic::AtomicUsize,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl MemoryReleaseReader {
        fn new(files: BTreeMap<(String, String), Vec<u8>>) -> Self {
            Self {
                files,
                verified: Mutex::new(BTreeMap::new()),
                hash_passes: std::sync::atomic::AtomicUsize::new(0),
                max_window_returned: std::sync::atomic::AtomicUsize::new(0),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl IoClient for MemoryReleaseReader {
        type Request = ReleaseFileLookup;
        type Response = ReleaseFileSlice;
        type Error = ArtifactFetchError;

        fn execute(&self, req: ReleaseFileLookup) -> Result<ReleaseFileSlice, ArtifactFetchError> {
            use std::sync::atomic::Ordering;
            self.calls.fetch_add(1, Ordering::SeqCst);
            let full = self
                .files
                .get(&(req.version.clone(), req.relative_path.clone()))
                .ok_or_else(|| ArtifactFetchError::NotFound(req.relative_path.clone()))?;
            if let Some(expected) = req.expected_sha256.as_deref() {
                if req.relative_path != "manifest.json" {
                    let key = (req.version.clone(), req.relative_path.clone());
                    let cached = self.verified.lock().unwrap().get(&key).cloned();
                    if cached.as_deref() != Some(expected) {
                        self.hash_passes.fetch_add(1, Ordering::SeqCst);
                        let actual = sha256_hex(full);
                        if actual != expected {
                            return Err(ArtifactFetchError::Integrity(format!(
                                "global artifact `{}` failed SHA-256 verification",
                                req.relative_path
                            )));
                        }
                        self.verified.lock().unwrap().insert(key, actual);
                    }
                }
            }
            let total_bytes = full.len() as u64;
            if req.offset > total_bytes {
                return Err(ArtifactFetchError::Invalid(
                    "fetch offset exceeds artifact size",
                ));
            }
            let start = usize::try_from(req.offset)
                .map_err(|_| ArtifactFetchError::Invalid("fetch offset overflow"))?;
            let end = start.saturating_add(req.max_bytes).min(full.len());
            let slice = full[start..end].to_vec();
            if req.relative_path != "manifest.json" {
                self.max_window_returned
                    .fetch_max(slice.len(), Ordering::SeqCst);
            }
            Ok(ReleaseFileSlice {
                bytes: slice,
                total_bytes,
            })
        }
    }

    #[test]
    fn service_restart_request_commits_idempotently_and_enqueues_orchestrator_subject() {
        let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
        let input = ServiceRestartRequestInput {
            service_role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            from_version: Some("000147-11111111".into()),
            target_version: "000148-ee58a139".into(),
            promotion_seq: 148,
            abi_epoch: 12,
            staged_manifest_sha256: "a".repeat(64),
            coupled_roles: vec![vec!["portal".into(), "source-agent".into()]],
        };
        let req_id = restart_request_id("portal", "000148-ee58a139");
        let first = request_service_restart(&store, "mission-control", &req_id, input.clone(), 100)
            .unwrap();
        let replay =
            request_service_restart(&store, "mission-control", &req_id, input.clone(), 200)
                .unwrap();
        assert_eq!(first, replay);

        let mut conflicting = input.clone();
        conflicting.staged_manifest_sha256 = "b".repeat(64);
        assert!(matches!(
            request_service_restart(&store, "mission-control", &req_id, conflicting, 300),
            Err(KernelError::Conflict(_))
        ));

        let broker = CaptureBroker(Mutex::new(Vec::new()));
        let relay = OutboxRelay::new(KernelOutboxAdapter::new(store), broker);
        assert_eq!(relay.run_once(16).unwrap(), 1);
        assert_eq!(relay.run_once(16).unwrap(), 0);
    }

    #[test]
    fn artifact_fetch_streams_verified_chunks_and_refuses_tampering_or_cross_role_paths() {
        use std::sync::atomic::Ordering;
        let bin_bytes = b"0123456789abcdef-mac-mini-binary".to_vec();
        let other_bytes = b"other-role-secret-binary".to_vec();
        let manifest = json!({
            "version": "000148-ee58a139",
            "promotion_seq": 148,
            "commit": "e".repeat(40),
            "artifacts": {
                "bin/forge-portal": sha256_hex(&bin_bytes),
                "bin/forge-pg-proxy": sha256_hex(&other_bytes),
                "abi/abi.json": sha256_hex(b"{}"),
            },
            "roles": {
                "portal": ["abi/abi.json", "bin/forge-portal"],
                "pg-proxy": ["abi/abi.json", "bin/forge-pg-proxy"],
            }
        });
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let manifest_sha = sha256_hex(&manifest_bytes);

        let mut reader = MemoryReleaseReader::new(BTreeMap::from([
            (
                ("000148-ee58a139".into(), "manifest.json".into()),
                manifest_bytes,
            ),
            (
                ("000148-ee58a139".into(), "bin/forge-portal".into()),
                bin_bytes.clone(),
            ),
            (
                ("000148-ee58a139".into(), "bin/forge-pg-proxy".into()),
                other_bytes,
            ),
        ]));

        let mut reassembled = Vec::new();
        let mut offset = 0u64;
        let mut chunks = 0usize;
        loop {
            let chunk = serve_artifact_fetch_chunk(
                &reader,
                "portal",
                &ReleaseArtifactFetchRequest {
                    version: "000148-ee58a139".into(),
                    role: "portal".into(),
                    artifact_path: "bin/forge-portal".into(),
                    manifest_sha256: manifest_sha.clone(),
                    offset,
                    max_bytes: 10,
                },
            )
            .unwrap();
            let decoded = decode_base64(&chunk.data_base64).unwrap();
            assert_eq!(sha256_hex(&decoded), chunk.chunk_sha256);
            reassembled.extend_from_slice(&decoded);
            offset += decoded.len() as u64;
            chunks += 1;
            if chunk.eof {
                break;
            }
        }
        assert!(chunks >= 3);
        assert_eq!(reassembled, bin_bytes);
        assert_eq!(reader.hash_passes.load(Ordering::SeqCst), 1);
        assert!(reader.max_window_returned.load(Ordering::SeqCst) <= 10);

        // Role-bound credential cannot select another role even with a valid manifest digest.
        let calls_before = reader.calls.load(Ordering::SeqCst);
        let forbidden = serve_artifact_fetch_chunk(
            &reader,
            "portal",
            &ReleaseArtifactFetchRequest {
                version: "000148-ee58a139".into(),
                role: "pg-proxy".into(),
                artifact_path: "bin/forge-pg-proxy".into(),
                manifest_sha256: manifest_sha.clone(),
                offset: 0,
                max_bytes: 64,
            },
        );
        assert!(matches!(forbidden, Err(ArtifactFetchError::Forbidden(_))));
        assert_eq!(reader.calls.load(Ordering::SeqCst), calls_before);

        // Cross-role path within own role is denied.
        let cross = serve_artifact_fetch_chunk(
            &reader,
            "portal",
            &ReleaseArtifactFetchRequest {
                version: "000148-ee58a139".into(),
                role: "portal".into(),
                artifact_path: "bin/forge-pg-proxy".into(),
                manifest_sha256: manifest_sha.clone(),
                offset: 0,
                max_bytes: 64,
            },
        );
        assert!(matches!(cross, Err(ArtifactFetchError::Invalid(_))));

        // Tampered artifact on disk fails integrity verification.
        reader.verified.lock().unwrap().clear();
        reader.files.insert(
            ("000148-ee58a139".into(), "bin/forge-portal".into()),
            b"tampered".to_vec(),
        );
        let tampered = serve_artifact_fetch_chunk(
            &reader,
            "portal",
            &ReleaseArtifactFetchRequest {
                version: "000148-ee58a139".into(),
                role: "portal".into(),
                artifact_path: "bin/forge-portal".into(),
                manifest_sha256: manifest_sha,
                offset: 0,
                max_bytes: 64,
            },
        );
        assert!(matches!(tampered, Err(ArtifactFetchError::Integrity(_))));
    }
}
