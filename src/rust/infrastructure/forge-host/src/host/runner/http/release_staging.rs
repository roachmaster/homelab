//! Scoped front-door admission adapters for:
//! - `release.service.restart_request@1` (`forge_service_stager` -> durable kernel orchestration + `FORGE_ORCHESTRATOR` outbox)
//! - `release.artifact.fetch@1` (`forge_mac_node` -> bounded manifest-verified, role-bound artifact streaming)

use super::{
    constant_time_eq, dispatch_destination, load_scoped_token, parse_body, request_id, Request,
    Services, CANONICAL_DISPATCH,
};
use forge_clients::jetstream::{
    CoreSubscription, Credentials, JetStreamSession, ORCHESTRATOR_INBOX_PREFIX,
    RELEASE_RECOVERY_SUBJECT,
};
use forge_core::io_client::IoClient;
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, VisibilityBoundary,
};
use forge_work::release_staging::{
    self, ArtifactFetchError, ReleaseArtifactFetchRequest, ReleaseFileLookup, ReleaseFileSlice,
    ARTIFACT_FETCH_DESTINATION, MAX_FETCH_REQUEST_BYTES, MAX_RESTART_REQUEST_BYTES,
    RESTART_REQUEST_DESTINATION,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

type KernelStorePort = dyn IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
    + Send
    + Sync;
type ReleaseFileReaderPort = dyn IoClient<Request = ReleaseFileLookup, Response = ReleaseFileSlice, Error = ArtifactFetchError>
    + Send
    + Sync;

const MAX_VERIFIED_CACHE_ENTRIES: usize = 256;
const ROLE_FETCH_TOKEN_PREFIX: &str = "mac-node-artifact-fetch.";
const ROLE_FETCH_TOKEN_SUFFIX: &str = ".token";
const LEGACY_UNBOUND_FETCH_TOKEN_FILE: &str = "mac-node-artifact-fetch.token";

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

pub fn recovery_subscription(
    environ: &std::collections::HashMap<String, String>,
) -> Result<CoreSubscription, String> {
    let endpoint = environ
        .get("FORGE_RELEASE_RECOVERY_NATS_URL")
        .filter(|endpoint| {
            endpoint
                .strip_prefix("nats://")
                .is_some_and(|address| address.parse::<std::net::SocketAddrV4>().is_ok())
        })
        .ok_or("missing release recovery broker URL")?;
    let credentials = environ
        .get("CREDENTIALS_DIRECTORY")
        .filter(|directory| !directory.is_empty())
        .ok_or("missing release recovery credentials directory")?;
    let path =
        std::path::Path::new(credentials).join("jetstream-release-recovery-responder.password");
    let password =
        std::fs::read_to_string(path).map_err(|_| "cannot read the release recovery credential")?;
    let session = JetStreamSession::connect_with_core(
        endpoint,
        Credentials {
            username: "release-recovery-responder".into(),
            password: password.trim().into(),
        },
        ORCHESTRATOR_INBOX_PREFIX,
    )
    .map_err(|error| format!("release recovery authentication failed: {error}"))?;
    session
        .subscribe_core(RELEASE_RECOVERY_SUBJECT)
        .map_err(|error| format!("release recovery subscription failed: {error}"))
}

pub fn serve_recovery(
    mut subscription: CoreSubscription,
    store: forge_postgres::PgKernelStore,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    use forge_work::release_staging::{RestartRecoveryRequest, RestartRecoveryResponse};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    while !stop.load(Ordering::SeqCst) {
        let Some(message) = subscription
            .receive(Duration::from_millis(250))
            .map_err(|err| err.to_string())?
        else {
            continue;
        };
        let response = if message.payload.len() > 4096 {
            RestartRecoveryResponse::Rejected
        } else {
            match serde_json::from_slice::<RestartRecoveryRequest>(&message.payload) {
                Err(_) => RestartRecoveryResponse::Rejected,
                Ok(request) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
                        .ok_or("release recovery clock out of range")?;
                    match store.recover_restart(request, now) {
                        Ok(response) => response,
                        Err(error) => {
                            eprintln!("forge-runner: release recovery store failed: {error}");
                            RestartRecoveryResponse::Rejected
                        }
                    }
                }
            }
        };
        let payload = serde_json::to_vec(&response).map_err(|err| err.to_string())?;
        if let Err(error) = message.reply.reply(payload) {
            eprintln!("forge-runner: release recovery response failed: {error}");
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VerifiedArtifact {
    expected_sha256: String,
    identity: FileIdentity,
}

fn file_identity(meta: &std::fs::Metadata) -> FileIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        }
    }
    #[cfg(not(unix))]
    {
        let (mtime_sec, mtime_nsec) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| (d.as_secs() as i64, d.subsec_nanos() as i64))
            .unwrap_or((0, 0));
        FileIdentity {
            dev: 0,
            ino: 0,
            len: meta.len(),
            mtime_sec,
            mtime_nsec,
        }
    }
}

/// Bounded range-reading filesystem adapter for `/global-release` (and optional
/// companion `/global-release-web` root, bypassing the publisher's pod-internal
/// absolute symlink for `web/*` slices).
pub struct GlobalReleaseDirReader {
    global_root: PathBuf,
    web_root: Option<PathBuf>,
    verified: Mutex<BTreeMap<(String, String), VerifiedArtifact>>,
    hash_passes: AtomicUsize,
}

impl GlobalReleaseDirReader {
    pub fn new(global_root: PathBuf) -> Self {
        Self::with_web_root(global_root, None)
    }

    pub fn with_web_root(global_root: PathBuf, web_root: Option<PathBuf>) -> Self {
        Self {
            global_root,
            web_root,
            verified: Mutex::new(BTreeMap::new()),
            hash_passes: AtomicUsize::new(0),
        }
    }

    pub fn hash_passes(&self) -> usize {
        self.hash_passes.load(Ordering::SeqCst)
    }

    fn resolve_path(&self, req: &ReleaseFileLookup) -> PathBuf {
        if req.relative_path.starts_with("web/") {
            if let Some(web_root) = &self.web_root {
                return web_root
                    .join("releases")
                    .join(&req.version)
                    .join(&req.relative_path);
            }
        }
        self.global_root
            .join("releases")
            .join(&req.version)
            .join(&req.relative_path)
    }
}

impl IoClient for GlobalReleaseDirReader {
    type Request = ReleaseFileLookup;
    type Response = ReleaseFileSlice;
    type Error = ArtifactFetchError;

    fn execute(&self, req: ReleaseFileLookup) -> Result<ReleaseFileSlice, ArtifactFetchError> {
        let path = self.resolve_path(&req);
        let mut file = File::open(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ArtifactFetchError::NotFound(req.relative_path.clone())
            } else {
                ArtifactFetchError::Io(err.to_string())
            }
        })?;
        let meta = file
            .metadata()
            .map_err(|err| ArtifactFetchError::Io(err.to_string()))?;
        if !meta.is_file() {
            return Err(ArtifactFetchError::Invalid(
                "release artifact must be a regular file",
            ));
        }
        let identity = file_identity(&meta);
        let total_bytes = identity.len;

        if let Some(expected_sha) = req.expected_sha256.as_deref() {
            if req.relative_path != "manifest.json" {
                let cache_key = (req.version.clone(), req.relative_path.clone());
                let cached_ok = self
                    .verified
                    .lock()
                    .map_err(|_| ArtifactFetchError::Io("verified cache lock poisoned".into()))?
                    .get(&cache_key)
                    .is_some_and(|entry| {
                        entry.expected_sha256 == expected_sha && entry.identity == identity
                    });
                if !cached_ok {
                    self.hash_passes.fetch_add(1, Ordering::SeqCst);
                    let actual_sha = release_staging::stream_sha256_hex(&mut file)?;
                    if actual_sha != expected_sha {
                        return Err(ArtifactFetchError::Integrity(format!(
                            "global artifact `{}` failed SHA-256 verification",
                            req.relative_path
                        )));
                    }
                    let mut guard = self.verified.lock().map_err(|_| {
                        ArtifactFetchError::Io("verified cache lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_VERIFIED_CACHE_ENTRIES && !guard.contains_key(&cache_key)
                    {
                        if let Some(oldest) = guard.keys().next().cloned() {
                            guard.remove(&oldest);
                        }
                    }
                    guard.insert(
                        cache_key,
                        VerifiedArtifact {
                            expected_sha256: expected_sha.to_string(),
                            identity,
                        },
                    );
                }
            }
        }

        if req.offset > total_bytes {
            return Err(ArtifactFetchError::Invalid(
                "fetch offset exceeds artifact size",
            ));
        }
        file.seek(SeekFrom::Start(req.offset))
            .map_err(|err| ArtifactFetchError::Io(err.to_string()))?;
        let to_read = usize::try_from(total_bytes - req.offset)
            .unwrap_or(req.max_bytes)
            .min(req.max_bytes);
        let mut buf = Vec::with_capacity(to_read);
        file.take(to_read as u64)
            .read_to_end(&mut buf)
            .map_err(|err| ArtifactFetchError::Io(err.to_string()))?;
        Ok(ReleaseFileSlice {
            bytes: buf,
            total_bytes,
        })
    }
}

pub struct ReleaseArtifactFetchIngress {
    reader: Arc<ReleaseFileReaderPort>,
    role_tokens: BTreeMap<String, String>,
}

impl ReleaseArtifactFetchIngress {
    pub fn for_global_roots(
        global_root: PathBuf,
        web_root: Option<PathBuf>,
        role_tokens: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        Self::with_reader_roles(
            Arc::new(GlobalReleaseDirReader::with_web_root(global_root, web_root)),
            role_tokens,
        )
    }

    pub fn with_reader_roles(
        reader: Arc<ReleaseFileReaderPort>,
        role_tokens: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        if role_tokens.is_empty() {
            return Err("artifact fetch requires at least one role-bound credential".into());
        }
        let mut seen: Vec<&str> = Vec::with_capacity(role_tokens.len());
        for (role, token) in &role_tokens {
            if !is_dns_label(role) {
                return Err(format!("invalid artifact fetch role `{role}`"));
            }
            if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!(
                    "invalid artifact fetch credential for role `{role}`"
                ));
            }
            if seen
                .iter()
                .any(|existing| constant_time_eq(existing, token))
            {
                return Err("artifact fetch role credentials must be pairwise distinct".into());
            }
            seen.push(token.as_str());
        }
        Ok(Self {
            reader,
            role_tokens,
        })
    }

    fn authenticate_role(&self, authorization: &[&str]) -> Option<&str> {
        if authorization.len() != 1 {
            return None;
        }
        let presented = authorization[0];
        let mut matched: Option<&str> = None;
        for (role, token) in &self.role_tokens {
            if constant_time_eq(presented, &format!("Bearer {token}")) {
                matched = Some(role.as_str());
            }
        }
        matched
    }
}

pub fn load_service_stager_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<String>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "service-stager.token", &reserved)
}

/// Load role-bound artifact fetch tokens from `CREDENTIALS_DIRECTORY/mac-node-artifact-fetch.<role>.token`.
/// Rejects the legacy unbound `mac-node-artifact-fetch.token` file and enforces disjointness
/// across all loaded roles and reserved runner credentials.
pub fn load_artifact_fetch_role_tokens(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<BTreeMap<String, String>, String> {
    let directory = env
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let dir_path = Path::new(directory);
    if dir_path.join(LEGACY_UNBOUND_FETCH_TOKEN_FILE).exists() {
        return Err(
            "unbound mac-node-artifact-fetch.token is not permitted; provision per-role mac-node-artifact-fetch.<role>.token files"
                .into(),
        );
    }
    let entries = match std::fs::read_dir(dir_path) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(_) => return Err("Unable to read artifact fetch credentials directory".into()),
    };
    let mut reserved_tokens: Vec<String> = reserved
        .iter()
        .flatten()
        .map(|token| (*token).to_string())
        .collect();
    let mut role_files: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "Unable to read artifact fetch credentials directory")?;
        let name = entry.file_name();
        let Some(file_name) = name.to_str() else {
            continue;
        };
        let Some(rest) = file_name.strip_prefix(ROLE_FETCH_TOKEN_PREFIX) else {
            continue;
        };
        let Some(role) = rest.strip_suffix(ROLE_FETCH_TOKEN_SUFFIX) else {
            continue;
        };
        if !is_dns_label(role) {
            return Err(format!(
                "Invalid role name in artifact fetch credential `{file_name}`"
            ));
        }
        role_files.push((role.to_string(), file_name.to_string()));
    }
    role_files.sort();
    let mut out = BTreeMap::new();
    for (role, file_name) in role_files {
        let reserved_refs: Vec<&str> = reserved_tokens.iter().map(String::as_str).collect();
        if let Some(token) = load_scoped_token(env, &file_name, &reserved_refs)? {
            reserved_tokens.push(token.clone());
            out.insert(role, token);
        }
    }
    Ok(out)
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
    let Some(authenticated_role) = ingress.authenticate_role(authorization) else {
        return (403, json!({"error": "denied"}), None);
    };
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
    if fetch_req.role != authenticated_role {
        return (403, json!({"error": "denied"}), None);
    }
    struct DynReader<'a>(&'a ReleaseFileReaderPort);
    impl IoClient for DynReader<'_> {
        type Request = ReleaseFileLookup;
        type Response = ReleaseFileSlice;
        type Error = ArtifactFetchError;
        fn execute(&self, req: ReleaseFileLookup) -> Result<ReleaseFileSlice, ArtifactFetchError> {
            self.0.execute(req)
        }
    }
    let (status, body) = match release_staging::serve_artifact_fetch_chunk(
        &DynReader(ingress.reader.as_ref()),
        authenticated_role,
        &fetch_req,
    ) {
        Ok(chunk) => match serde_json::to_value(chunk) {
            Ok(value) => (200, value),
            Err(_) => (503, json!({"error": "unavailable"})),
        },
        Err(ArtifactFetchError::Forbidden(_)) => (403, json!({"error": "denied"})),
        Err(ArtifactFetchError::Invalid(_)) => (400, json!({"error": "invalid_request"})),
        Err(ArtifactFetchError::NotFound(_)) => (404, json!({"error": "not_found"})),
        Err(ArtifactFetchError::Integrity(_)) => (409, json!({"error": "integrity_mismatch"})),
        Err(ArtifactFetchError::Io(_)) => (503, json!({"error": "unavailable"})),
    };
    (status, body, None)
}
