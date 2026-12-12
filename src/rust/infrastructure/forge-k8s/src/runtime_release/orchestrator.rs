//! `forge-release-orchestrator`: the sole `apps/v1` Deployment restart consumer.
//!
//! It admits `release.service.restart_request@1`, releases services in dependency
//! order, releases ABI-coupled roles together when `abi_epoch` increments, drains
//! and boots from `/owned/latest`, and on a readiness miss reverts
//! `/owned/latest` to `/owned/previous` inside [`RELEASE_RESTART_BOUND`] before
//! filing `FORGE_DEFECTS` (`failed_tier = release`).

use crate::error::K8sError;
use forge_clients::fs::{FsError, FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Default rollout readiness watch and mechanical rollback budget.
pub const RELEASE_RESTART_BOUND: Duration = Duration::from_secs(120);
/// Startup environment variable overriding [`RELEASE_RESTART_BOUND`] in the binary.
pub const ORCHESTRATOR_READY_TIMEOUT_ENV: &str = "FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS";
pub const ORCHESTRATOR_CONSUMER: &str = "forge-release-orchestrator";
pub const DEFECT_STREAM: &str = "FORGE_DEFECTS";
pub const DEFECT_TIER: &str = "release";

/// Parse an injected `FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS` value into a
/// rollout readiness watch bound, defaulting to [`RELEASE_RESTART_BOUND`]
/// (120 seconds) when unset, empty, zero, or unparsable.
pub fn parse_readiness_bound(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|&secs| secs > 0)
        .map(Duration::from_secs)
        .unwrap_or(RELEASE_RESTART_BOUND)
}

/// `pg-proxy`, then `event-relay`, then core workers, then `mcp` / `portal`.
pub const RESTART_ORDER: [&str; 8] = [
    "pg-proxy",
    "event-relay",
    "ci",
    "branch-guardian",
    "github-observer",
    "source-agent",
    "mcp",
    "portal",
];

const COUPLED_ON_EPOCH: [[&str; 2]; 2] = [["pg-proxy", "event-relay"], ["portal", "source-agent"]];

const SERVICES: &[(&str, &str, &str)] = &[
    ("portal", "mission-control", "forge-portal"),
    ("mcp", "mission-control", "forge-mcp"),
    ("source-agent", "mission-control", "forge-source-agent"),
    ("ci", "cicd", "forge-ci-planner"),
    ("pg-proxy", "database", "forge-pg-proxy"),
    ("event-relay", "cicd", "forge-event-relay"),
    ("branch-guardian", "cicd", "forge-branch-guardian"),
    ("github-observer", "cicd", "forge-github-observer"),
];

/// One admitted `release.service.restart_request@1` payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestartRequest {
    pub event_id: String,
    pub service_role: String,
    pub namespace: String,
    pub deployment: String,
    pub from_version: Option<String>,
    pub target_version: String,
    pub abi_epoch: u32,
    pub staged_manifest_sha256: String,
}

/// Deployment restart port. Production patches and watches `apps/v1` only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployRequest {
    Restart {
        namespace: String,
        deployment: String,
    },
    WatchReadiness {
        namespace: String,
        deployment: String,
        bound: Duration,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployResponse {
    Restarted,
    Readiness { ready: bool, startup_log: String },
}

/// Owned-slice pointer port. The revert is a symlink replace, not a shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerRequest {
    RevertLatestToPrevious { role: String },
    PruneExcept { role: String, keep: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerResponse {
    Reverted {
        previous_version: String,
    },
    /// `/owned/previous` is absent, so no symlink revert was performed.
    NoPrevious,
    Pruned {
        removed: Vec<String>,
    },
}

/// Defect filed on `FORGE_DEFECTS` after a failed boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefectRecord {
    pub stream: String,
    pub subject: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settlement {
    Activated { version: String },
    RolledBack { previous_version: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrchestratorOutcome {
    pub service_role: String,
    pub settlement: Settlement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Activated {
    version: String,
    abi_epoch: u32,
}

/// Orders and executes one restart wave over injected ports.
pub struct ReleaseOrchestrator<D, P, N> {
    deploy: D,
    pointers: P,
    defects: N,
    readiness_bound: Duration,
    pending: BTreeMap<String, RestartRequest>,
    activated: BTreeMap<String, Activated>,
}

impl<D, P, N> ReleaseOrchestrator<D, P, N>
where
    D: IoClient<Request = DeployRequest, Response = DeployResponse, Error = K8sError>,
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
    N: IoClient<Request = DefectRecord, Response = (), Error = K8sError>,
{
    pub fn new(deploy: D, pointers: P, defects: N) -> Self {
        Self::with_readiness_bound(deploy, pointers, defects, RELEASE_RESTART_BOUND)
    }

    pub fn with_readiness_bound(
        deploy: D,
        pointers: P,
        defects: N,
        readiness_bound: Duration,
    ) -> Self {
        Self {
            deploy,
            pointers,
            defects,
            readiness_bound,
            pending: BTreeMap::new(),
            activated: BTreeMap::new(),
        }
    }

    pub fn readiness_bound(&self) -> Duration {
        self.readiness_bound
    }

    pub fn is_pending(&self, role: &str) -> bool {
        self.pending.contains_key(role)
    }

    pub fn activated_version(&self, role: &str) -> Option<&str> {
        self.activated.get(role).map(|row| row.version.as_str())
    }

    /// Validate and buffer `incoming`, then release every ready batch.
    pub fn drive(
        &mut self,
        incoming: Vec<RestartRequest>,
    ) -> Result<Vec<OrchestratorOutcome>, K8sError> {
        for request in &incoming {
            validate_request(request)?;
        }
        for request in incoming {
            self.insert(request);
        }
        let mut outcomes = Vec::new();
        while let Some(batch) = self.select_batch() {
            outcomes.extend(self.run_batch(&batch)?);
        }
        Ok(outcomes)
    }

    fn insert(&mut self, request: RestartRequest) {
        if self
            .activated
            .get(&request.service_role)
            .is_some_and(|row| row.version == request.target_version)
        {
            return;
        }
        if let Some(existing) = self.pending.get(&request.service_role) {
            if existing.event_id == request.event_id
                || seq(&existing.target_version) > seq(&request.target_version)
            {
                return;
            }
        }
        self.pending.insert(request.service_role.clone(), request);
    }

    fn select_batch(&self) -> Option<Vec<String>> {
        for role in RESTART_ORDER {
            let Some(request) = self.pending.get(role) else {
                continue;
            };
            if let Some(group) = self.coupled_group(role, request.abi_epoch) {
                if !self.group_ready(group, request.abi_epoch) {
                    return None;
                }
                if role != group[0] {
                    continue;
                }
                return Some(group.into_iter().map(str::to_string).collect());
            }
            if !self.predecessors_clear(role) {
                return None;
            }
            return Some(vec![role.to_string()]);
        }
        None
    }

    fn coupled_group(&self, role: &str, epoch: u32) -> Option<[&'static str; 2]> {
        let partner = coupled_partner(role)?;
        let bump = self.epoch_increments(role, epoch) || self.epoch_increments(partner, epoch);
        bump.then(|| ordered_pair(role, partner))
    }

    fn epoch_increments(&self, role: &str, epoch: u32) -> bool {
        self.activated
            .get(role)
            .is_some_and(|row| epoch > row.abi_epoch)
    }

    fn group_ready(&self, group: [&str; 2], epoch: u32) -> bool {
        group.iter().all(|role| {
            self.pending
                .get(*role)
                .is_some_and(|request| request.abi_epoch == epoch)
        }) && self.predecessors_clear(group[0])
    }

    fn predecessors_clear(&self, role: &str) -> bool {
        RESTART_ORDER
            .iter()
            .take_while(|candidate| **candidate != role)
            .all(|earlier| !self.pending.contains_key(*earlier))
    }

    fn run_batch(&mut self, roles: &[String]) -> Result<Vec<OrchestratorOutcome>, K8sError> {
        let requests: Vec<RestartRequest> = roles
            .iter()
            .map(|role| {
                self.pending.get(role).cloned().ok_or_else(|| {
                    K8sError::Validation(format!("missing pending request for {role}"))
                })
            })
            .collect::<Result<_, _>>()?;
        for request in &requests {
            self.restart(request)?;
        }
        let mut watches = Vec::with_capacity(requests.len());
        for request in &requests {
            watches.push(self.watch(request)?);
        }
        if watches.iter().all(|watch| watch.ready) {
            requests
                .iter()
                .map(|request| self.activate(request))
                .collect()
        } else {
            let mut outcomes = Vec::with_capacity(requests.len());
            for (request, watch) in requests.iter().zip(watches.iter()) {
                outcomes.push(self.rollback(request, &watch.startup_log)?);
            }
            Ok(outcomes)
        }
    }

    fn restart(&self, request: &RestartRequest) -> Result<(), K8sError> {
        match self.deploy.execute(DeployRequest::Restart {
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
        })? {
            DeployResponse::Restarted => Ok(()),
            DeployResponse::Readiness { .. } => Err(K8sError::Validation(
                "deployment restart port returned a readiness observation".into(),
            )),
        }
    }

    fn watch(&self, request: &RestartRequest) -> Result<Readiness, K8sError> {
        match self.deploy.execute(DeployRequest::WatchReadiness {
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
            bound: self.readiness_bound,
        })? {
            DeployResponse::Readiness { ready, startup_log } => {
                Ok(Readiness { ready, startup_log })
            }
            DeployResponse::Restarted => Err(K8sError::Validation(
                "readiness watch returned a restart acknowledgement".into(),
            )),
        }
    }

    fn activate(&mut self, request: &RestartRequest) -> Result<OrchestratorOutcome, K8sError> {
        let mut keep = vec![request.target_version.clone()];
        if let Some(previous) = &request.from_version {
            keep.push(previous.clone());
        }
        self.pointers.execute(PointerRequest::PruneExcept {
            role: request.service_role.clone(),
            keep,
        })?;
        self.activated.insert(
            request.service_role.clone(),
            Activated {
                version: request.target_version.clone(),
                abi_epoch: request.abi_epoch,
            },
        );
        self.pending.remove(&request.service_role);
        Ok(OrchestratorOutcome {
            service_role: request.service_role.clone(),
            settlement: Settlement::Activated {
                version: request.target_version.clone(),
            },
        })
    }

    fn rollback(
        &mut self,
        request: &RestartRequest,
        startup_log: &str,
    ) -> Result<OrchestratorOutcome, K8sError> {
        let previous_version = if request.from_version.is_none() {
            None
        } else {
            match self
                .pointers
                .execute(PointerRequest::RevertLatestToPrevious {
                    role: request.service_role.clone(),
                })? {
                PointerResponse::Reverted { previous_version } => Some(previous_version),
                PointerResponse::NoPrevious => None,
                PointerResponse::Pruned { .. } => {
                    return Err(K8sError::Validation(
                        "owned pointer revert returned a prune result".into(),
                    ))
                }
            }
        };
        if previous_version.is_some() {
            self.restart(request)?;
            let _ = self.watch(request)?;
        }
        self.file_defect(
            request,
            previous_version.as_deref(),
            startup_log,
            previous_version.is_some(),
        )?;
        self.pending.remove(&request.service_role);
        Ok(OrchestratorOutcome {
            service_role: request.service_role.clone(),
            settlement: Settlement::RolledBack { previous_version },
        })
    }

    fn file_defect(
        &self,
        request: &RestartRequest,
        previous_version: Option<&str>,
        startup_log: &str,
        reverted: bool,
    ) -> Result<(), K8sError> {
        let log = startup_log.chars().take(4096).collect::<String>();
        let body = DefectBody {
            schema_version: 1,
            failed_tier: DEFECT_TIER,
            service_role: request.service_role.clone(),
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
            target_version: request.target_version.clone(),
            previous_version: previous_version.map(str::to_string),
            abi_epoch: request.abi_epoch,
            staged_manifest_sha256: request.staged_manifest_sha256.clone(),
            startup_log: log,
            reverted,
        };
        let payload = serde_json::to_vec(&body).map_err(|err| K8sError::Parse(err.to_string()))?;
        self.defects.execute(DefectRecord {
            stream: DEFECT_STREAM.into(),
            subject: format!("forge.defects.release.{}", request.service_role),
            payload,
        })?;
        Ok(())
    }
}

struct Readiness {
    ready: bool,
    startup_log: String,
}

#[derive(Serialize)]
struct DefectBody {
    schema_version: u16,
    failed_tier: &'static str,
    service_role: String,
    namespace: String,
    deployment: String,
    target_version: String,
    previous_version: Option<String>,
    abi_epoch: u32,
    staged_manifest_sha256: String,
    startup_log: String,
    reverted: bool,
}

/// Parse the 10-field `release.service.restart_request@1` broker payload.
pub fn parse_restart_payload(bytes: &[u8]) -> Result<RestartRequest, K8sError> {
    if bytes.len() > 8 * 1024 {
        return Err(K8sError::Validation("restart payload exceeds 8 KiB".into()));
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|err| K8sError::Parse(err.to_string()))?;
    let object = value
        .as_object()
        .filter(|fields| fields.len() == 10)
        .ok_or_else(|| K8sError::Validation("restart payload must have 10 fields".into()))?;
    let field = |name: &str| {
        object
            .get(name)
            .ok_or_else(|| K8sError::Validation(format!("missing {name}")))
    };
    if field("schema_version")?.as_u64() != Some(1)
        || field("kind")?.as_str() != Some("release.service.restart_request@1")
    {
        return Err(K8sError::Validation("unsupported restart payload".into()));
    }
    let event_id = required_str(field("event_id")?)?;
    if !is_uuid(&event_id) {
        return Err(K8sError::Validation(
            "restart event_id is not a uuid".into(),
        ));
    }
    let from_version = match field("from_version")? {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text.clone()),
        _ => {
            return Err(K8sError::Validation(
                "from_version must be a string or null".into(),
            ))
        }
    };
    let request = RestartRequest {
        event_id,
        service_role: required_str(field("service_role")?)?,
        namespace: required_str(field("namespace")?)?,
        deployment: required_str(field("deployment")?)?,
        from_version,
        target_version: required_str(field("target_version")?)?,
        abi_epoch: field("abi_epoch")?
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| K8sError::Validation("abi_epoch must be a u32".into()))?,
        staged_manifest_sha256: required_str(field("staged_manifest_sha256")?)?,
    };
    validate_request(&request)?;
    Ok(request)
}

fn required_str(value: &serde_json::Value) -> Result<String, K8sError> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .ok_or_else(|| K8sError::Validation("expected a non-empty string".into()))
}

pub fn validate_request(request: &RestartRequest) -> Result<(), K8sError> {
    let identity = SERVICES
        .iter()
        .find(|(role, _, _)| *role == request.service_role)
        .ok_or_else(|| K8sError::Validation("unknown service role".into()))?;
    if request.namespace != identity.1 || request.deployment != identity.2 {
        return Err(K8sError::Validation(
            "restart request deployment does not match the role allowlist".into(),
        ));
    }
    if !valid_version(&request.target_version)
        || request.abi_epoch == 0
        || !is_hex(&request.staged_manifest_sha256, 64)
        || !is_uuid(&request.event_id)
        || request
            .from_version
            .as_deref()
            .is_some_and(|previous| !valid_version(previous) || previous == request.target_version)
    {
        return Err(K8sError::Validation(
            "invalid service restart request".into(),
        ));
    }
    Ok(())
}

fn valid_version(value: &str) -> bool {
    let Some((seq_text, short_commit)) = value.split_once('-') else {
        return false;
    };
    (6..=20).contains(&seq_text.len())
        && seq_text.bytes().all(|byte| byte.is_ascii_digit())
        && short_commit.len() == 8
        && is_hex(short_commit, 8)
}

fn is_uuid(value: &str) -> bool {
    let mut parts = value.split('-');
    let widths = [8, 4, 4, 4, 12];
    widths
        .iter()
        .all(|width| parts.next().is_some_and(|part| is_hex(part, *width)))
        && parts.next().is_none()
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn seq(version: &str) -> u64 {
    version
        .split_once('-')
        .and_then(|(seq_text, _)| seq_text.parse().ok())
        .unwrap_or(0)
}

fn coupled_partner(role: &str) -> Option<&'static str> {
    COUPLED_ON_EPOCH.iter().find_map(|pair| {
        if pair[0] == role {
            Some(pair[1])
        } else if pair[1] == role {
            Some(pair[0])
        } else {
            None
        }
    })
}

fn ordered_pair(left: &str, right: &str) -> [&'static str; 2] {
    let left_at = RESTART_ORDER
        .iter()
        .position(|role| *role == left)
        .unwrap_or(0);
    let right_at = RESTART_ORDER
        .iter()
        .position(|role| *role == right)
        .unwrap_or(0);
    if left_at <= right_at {
        [RESTART_ORDER[left_at], RESTART_ORDER[right_at]]
    } else {
        [RESTART_ORDER[right_at], RESTART_ORDER[left_at]]
    }
}

/// Filesystem adapter that rewrites `/owned/latest` onto `/owned/previous`.
pub struct FsOwnedPointer<F> {
    fs: F,
    roots: BTreeMap<String, PathBuf>,
}

impl<F> FsOwnedPointer<F> {
    pub fn new(fs: F, roots: BTreeMap<String, PathBuf>) -> Self {
        Self { fs, roots }
    }

    fn root(&self, role: &str) -> Result<&Path, K8sError> {
        self.roots
            .get(role)
            .map(PathBuf::as_path)
            .ok_or_else(|| K8sError::Validation(format!("no owned root configured for {role}")))
    }
}

impl<F> IoClient for FsOwnedPointer<F>
where
    F: FsOps,
{
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match request {
            PointerRequest::RevertLatestToPrevious { role } => {
                let root = self.root(&role)?;
                let previous_link = root.join("previous");
                if !is_symlink(&self.fs, &previous_link)? && !exists(&self.fs, &previous_link)? {
                    return Ok(PointerResponse::NoPrevious);
                }
                let Some(previous) = read_link_optional(&self.fs, &previous_link)? else {
                    return Ok(PointerResponse::NoPrevious);
                };
                let version = previous
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| valid_version(name))
                    .ok_or_else(|| {
                        K8sError::Validation(
                            "previous owned pointer is not a release version".into(),
                        )
                    })?;
                let latest = root.join("latest");
                if is_symlink(&self.fs, &latest)? || exists(&self.fs, &latest)? {
                    self.fs
                        .execute(FsRequest::RemoveFile(latest.clone()))
                        .map_err(fs_err)?;
                }
                self.fs
                    .execute(FsRequest::SymlinkDir {
                        target: previous.clone(),
                        link: latest,
                    })
                    .map_err(fs_err)?;
                Ok(PointerResponse::Reverted {
                    previous_version: version.to_string(),
                })
            }
            PointerRequest::PruneExcept { role, keep } => {
                let versions = self.root(&role)?.join("versions");
                let entries = match self.fs.execute(FsRequest::ListDir(versions.clone())) {
                    Ok(FsResponse::Entries(entries)) => entries,
                    Ok(_) => {
                        return Err(K8sError::Io(
                            "owned version listing was not a directory".into(),
                        ))
                    }
                    Err(FsError::NotFound(_)) => Vec::new(),
                    Err(err) => return Err(fs_err(err)),
                };
                let mut removed = Vec::new();
                for entry in entries {
                    if keep.iter().any(|kept| kept == &entry) || !valid_version(&entry) {
                        continue;
                    }
                    self.fs
                        .execute(FsRequest::RemoveDirAll(versions.join(&entry)))
                        .map_err(fs_err)?;
                    removed.push(entry);
                }
                removed.sort();
                Ok(PointerResponse::Pruned { removed })
            }
        }
    }
}

fn is_symlink<F: FsOps>(fs: &F, path: &Path) -> Result<bool, K8sError> {
    match fs
        .execute(FsRequest::IsSymlink(path.to_path_buf()))
        .map_err(fs_err)?
    {
        FsResponse::Bool(flag) => Ok(flag),
        _ => Err(K8sError::Io(format!(
            "is_symlink {} returned non-boolean",
            path.display()
        ))),
    }
}

fn exists<F: FsOps>(fs: &F, path: &Path) -> Result<bool, K8sError> {
    match fs
        .execute(FsRequest::Exists(path.to_path_buf()))
        .map_err(fs_err)?
    {
        FsResponse::Bool(flag) => Ok(flag),
        _ => Err(K8sError::Io(format!(
            "exists {} returned non-boolean",
            path.display()
        ))),
    }
}

fn read_link_optional<F: FsOps>(fs: &F, path: &Path) -> Result<Option<PathBuf>, K8sError> {
    match fs.execute(FsRequest::ReadLink(path.to_path_buf())) {
        Ok(FsResponse::Path(target)) => Ok(Some(target)),
        Ok(_) => Err(K8sError::Io(format!(
            "read_link {} returned no path",
            path.display()
        ))),
        Err(FsError::NotFound(_)) => Ok(None),
        Err(err) => Err(fs_err(err)),
    }
}

fn fs_err(err: FsError) -> K8sError {
    K8sError::Io(err.to_string())
}

#[cfg(test)]
#[path = "orchestrator_tests.rs"]
mod tests;
