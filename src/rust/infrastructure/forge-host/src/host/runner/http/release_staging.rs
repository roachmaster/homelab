//! Scoped front-door admission adapters for:
//! - `release.service.restart_request@1` (`forge_service_stager` -> durable kernel orchestration + `FORGE_ORCHESTRATOR` outbox)
//! - `release.artifact.fetch@1` (`forge_mac_node` -> bounded manifest-verified role artifact streaming)

use super::{
    constant_time_eq, dispatch_destination, load_scoped_token, parse_body, request_id, Request,
    Services, CANONICAL_DISPATCH,
};
use forge_core::io_client::IoClient;
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, VisibilityBoundary,
};
use forge_work::release_staging::{
    self, ArtifactFetchError, ReleaseArtifactFetchRequest, ReleaseFileLookup,
    ARTIFACT_FETCH_DESTINATION, MAX_FETCH_REQUEST_BYTES, MAX_RESTART_REQUEST_BYTES,
    RESTART_REQUEST_DESTINATION,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

type KernelStorePort = dyn IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
    + Send
    + Sync;
type ReleaseFileReaderPort = dyn IoClient<Request = ReleaseFileLookup, Response = Vec<u8>, Error = ArtifactFetchError>
    + Send
    + Sync;

pub struct ServiceStagerIngress {
    store: Arc<KernelStorePort>,
    owner_id: String,
    token: String,
}

impl ServiceStagerIngress {
    pub fn for_postgres(config: PgConfig, token: String) -> Self {
        let owner_id = config.owner.clone();
        let store = PgKernelStore::new(config, VisibilityBoundary::Internal);
        Self {
            store: Arc::new(store),
            owner_id,
            token,
        }
    }

    pub fn with_store(store: Arc<KernelStorePort>, owner_id: String, token: String) -> Self {
        Self {
            store,
            owner_id,
            token,
        }
    }
}

pub struct GlobalReleaseDirReader {
    global_root: PathBuf,
}

impl GlobalReleaseDirReader {
    pub fn new(global_root: PathBuf) -> Self {
        Self { global_root }
    }
}

impl IoClient for GlobalReleaseDirReader {
    type Request = ReleaseFileLookup;
    type Response = Vec<u8>;
    type Error = ArtifactFetchError;

    fn execute(&self, req: ReleaseFileLookup) -> Result<Vec<u8>, ArtifactFetchError> {
        let path = self
            .global_root
            .join("releases")
            .join(&req.version)
            .join(&req.relative_path);
        std::fs::read(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ArtifactFetchError::NotFound(req.relative_path)
            } else {
                ArtifactFetchError::Io(err.to_string())
            }
        })
    }
}

pub struct ReleaseArtifactFetchIngress {
    reader: Arc<ReleaseFileReaderPort>,
    token: String,
}

impl ReleaseArtifactFetchIngress {
    pub fn for_global_root(global_root: PathBuf, token: String) -> Self {
        Self {
            reader: Arc::new(GlobalReleaseDirReader::new(global_root)),
            token,
        }
    }

    pub fn with_reader(reader: Arc<ReleaseFileReaderPort>, token: String) -> Self {
        Self { reader, token }
    }
}

pub fn load_service_stager_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<String>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "service-stager.token", &reserved)
}

pub fn load_artifact_fetch_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<String>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "mac-node-artifact-fetch.token", &reserved)
}

pub(super) fn dispatch_restart_request(
    services: &Services,
    request: &Request,
    authorization: &[&str],
) -> (u16, Value, Option<&'static str>) {
    let Some(ingress) = &services.service_stager else {
        return (403, json!({"error": "denied"}), None);
    };
    if authorization.len() != 1
        || !constant_time_eq(authorization[0], &format!("Bearer {}", ingress.token))
    {
        return (403, json!({"error": "denied"}), None);
    }
    if request.path != CANONICAL_DISPATCH {
        return (404, json!({"error": "not_found"}), None);
    }
    if request.method != "POST" {
        return (405, json!({"error": "method_not_allowed"}), Some("POST"));
    }
    if dispatch_destination(&request.headers).as_deref() != Ok(RESTART_REQUEST_DESTINATION)
        || !request.body_headers_ok
    {
        return (400, json!({"error": "invalid_request"}), None);
    }
    let Some(req_id) = request_id(&request.headers) else {
        return (400, json!({"error": "invalid_request"}), None);
    };
    let Ok(input) = parse_body(&request.body, MAX_RESTART_REQUEST_BYTES)
        .and_then(|value| serde_json::from_value(value).map_err(|_| ()))
    else {
        return (400, json!({"error": "invalid_request"}), None);
    };
    let Some(now) = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
    else {
        return (503, json!({"error": "unavailable"}), None);
    };
    let (status, body) = match release_staging::request_service_restart(
        ingress.store.as_ref(),
        &ingress.owner_id,
        &req_id,
        input,
        now,
    ) {
        Ok(event_id) => (202, json!({"event_id": event_id, "request_id": req_id})),
        Err(KernelError::Validation(_) | KernelError::PayloadCodec(_)) => {
            (400, json!({"error": "invalid_request"}))
        }
        Err(KernelError::Conflict(_)) => (409, json!({"error": "conflict"})),
        Err(_) => (503, json!({"error": "unavailable"})),
    };
    (status, body, None)
}

pub(super) fn dispatch_artifact_fetch(
    services: &Services,
    request: &Request,
    authorization: &[&str],
) -> (u16, Value, Option<&'static str>) {
    let Some(ingress) = &services.artifact_fetch else {
        return (403, json!({"error": "denied"}), None);
    };
    if authorization.len() != 1
        || !constant_time_eq(authorization[0], &format!("Bearer {}", ingress.token))
    {
        return (403, json!({"error": "denied"}), None);
    }
    if request.path != CANONICAL_DISPATCH {
        return (404, json!({"error": "not_found"}), None);
    }
    if request.method != "POST" {
        return (405, json!({"error": "method_not_allowed"}), Some("POST"));
    }
    if dispatch_destination(&request.headers).as_deref() != Ok(ARTIFACT_FETCH_DESTINATION)
        || !request.body_headers_ok
    {
        return (400, json!({"error": "invalid_request"}), None);
    }
    if request_id(&request.headers).is_none() {
        return (400, json!({"error": "invalid_request"}), None);
    }
    let Ok(fetch_req) = parse_body(&request.body, MAX_FETCH_REQUEST_BYTES).and_then(|value| {
        serde_json::from_value::<ReleaseArtifactFetchRequest>(value).map_err(|_| ())
    }) else {
        return (400, json!({"error": "invalid_request"}), None);
    };
    struct DynReader<'a>(&'a ReleaseFileReaderPort);
    impl IoClient for DynReader<'_> {
        type Request = ReleaseFileLookup;
        type Response = Vec<u8>;
        type Error = ArtifactFetchError;
        fn execute(&self, req: ReleaseFileLookup) -> Result<Vec<u8>, ArtifactFetchError> {
            self.0.execute(req)
        }
    }
    let (status, body) = match release_staging::serve_artifact_fetch_chunk(
        &DynReader(ingress.reader.as_ref()),
        &fetch_req,
    ) {
        Ok(chunk) => match serde_json::to_value(chunk) {
            Ok(value) => (200, value),
            Err(_) => (503, json!({"error": "unavailable"})),
        },
        Err(ArtifactFetchError::Invalid(_)) => (400, json!({"error": "invalid_request"})),
        Err(ArtifactFetchError::NotFound(_)) => (404, json!({"error": "not_found"})),
        Err(ArtifactFetchError::Integrity(_)) => (409, json!({"error": "integrity_mismatch"})),
        Err(ArtifactFetchError::Io(_)) => (503, json!({"error": "unavailable"})),
    };
    (status, body, None)
}
