//! In-memory test doubles for `forge_work::publication::boot`.
//!
//! Exposed under `#[cfg(any(test, feature = "test-doubles"))]` so cross-crate
//! host tests and `forge-scene` BDD suites can satisfy the exact same
//! `PreparedGroup` bindings without touching PostgreSQL, Jenkins, disk, or
//! subprocesses.

use crate::publication::artifact_identity::ArtifactManifest;
use crate::publication::artifact_source::{MemorySourceConfig, SourceLimits};
use crate::publication::boot::fs::{
    PublicationFsError, PublicationFsRequest, PublicationFsResponse,
};
use crate::publication::boot::{BootError, JENKINS_CLIENT_BINDING, STORE_BINDING};
use crate::publication::delivery_stores::{
    DeliveryStorePort, MergeStorePort, NativeMergeFailureError, PostMergeStorePort,
    StageEvidencePort,
};
use crate::publication::delivery_stores::{ReleaseRefAttempt, ReleaseRefOutcome, ReleaseRefTarget};
use crate::publication::publication_clients::ProviderError;
use crate::worker::boot::PROCESS_EXEC_BINDING;
use crate::worker::process_exec::{ProcessOutput, ProcessRequest};
use crate::worker::WorkerError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_STORE_GROUP_ID: &str = "forge.work_publication.memory_store";
pub const MEMORY_UPSTREAM_GROUP_ID: &str = "forge.work_publication.memory_upstream";

/// In-memory `ProcessRequest` `IoClient` double recording every invocation.
#[derive(Clone, Debug)]
pub struct StubExec {
    responses: Arc<Mutex<VecDeque<Result<ProcessOutput, WorkerError>>>>,
    fallback: Result<ProcessOutput, WorkerError>,
    recorded: Arc<Mutex<Vec<ProcessRequest>>>,
}

impl StubExec {
    pub fn ok(exit_code: i32, stdout: &[u8], stderr: &[u8]) -> Self {
        Self {
            responses: Arc::new(Mutex::new(VecDeque::new())),
            fallback: Ok(ProcessOutput {
                exit_code,
                stdout: stdout.to_vec(),
                stderr: stderr.to_vec(),
            }),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn err(error: WorkerError) -> Self {
        Self {
            responses: Arc::new(Mutex::new(VecDeque::new())),
            fallback: Err(error),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn scripted(responses: Vec<Result<ProcessOutput, WorkerError>>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses.into())),
            fallback: Err(WorkerError::Protocol(
                "StubExec queue exhausted".to_string(),
            )),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn recorded_requests(&self) -> Vec<ProcessRequest> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn call_count(&self) -> usize {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

impl Default for StubExec {
    fn default() -> Self {
        Self::ok(0, b"", b"")
    }
}

impl IoClient for StubExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        let next = self
            .responses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front();
        next.unwrap_or_else(|| self.fallback.clone())
    }
}

/// In-memory artifact source built from explicit `(path, mode, bytes)` entries.
#[derive(Clone, Debug)]
pub struct MemoryArtifactSource {
    config: MemorySourceConfig,
}

impl MemoryArtifactSource {
    pub fn new(
        files: Vec<(String, String, Vec<u8>)>,
        limits: SourceLimits,
    ) -> Result<Self, String> {
        Ok(Self {
            config: MemorySourceConfig::new(files, limits)?,
        })
    }

    pub fn acquire(&self) -> Result<ArtifactManifest, String> {
        use crate::publication::artifact_identity::ArtifactEntry;
        use sha2::{Digest, Sha256};

        let entries: Vec<ArtifactEntry> = self
            .config
            .files
            .iter()
            .map(|(path, mode, data)| {
                ArtifactEntry::new(
                    path,
                    mode,
                    data.len() as i64,
                    &format!("{:x}", Sha256::digest(data)),
                )
            })
            .collect::<Result<_, _>>()?;
        ArtifactManifest::new(entries)
    }
}

#[derive(Default, Debug)]
struct MemoryFsState {
    files: BTreeMap<PathBuf, Vec<u8>>,
    snapshots: BTreeMap<PathBuf, Value>,
    artifacts: BTreeMap<PathBuf, MemoryArtifactSource>,
}

/// In-memory `PublicationFsRequest` `IoClient` double with zero OS disk access.
#[derive(Clone, Default, Debug)]
pub struct MemoryPublicationFs {
    state: Arc<Mutex<MemoryFsState>>,
}

impl MemoryPublicationFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed_file(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .files
            .insert(path.into(), bytes.into());
    }

    pub fn seed_snapshot(&self, path: impl Into<PathBuf>, value: Value) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshots
            .insert(path.into(), value);
    }

    pub fn seed_artifacts(&self, root: impl Into<PathBuf>, source: MemoryArtifactSource) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .artifacts
            .insert(root.into(), source);
    }

    pub fn snapshot(&self, path: &std::path::Path) -> Option<Value> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshots
            .get(path)
            .cloned()
    }

    pub fn file_bytes(&self, path: &std::path::Path) -> Option<Vec<u8>> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .files
            .get(path)
            .cloned()
    }
}

impl IoClient for MemoryPublicationFs {
    type Request = PublicationFsRequest;
    type Response = PublicationFsResponse;
    type Error = PublicationFsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            PublicationFsRequest::ReadPrivate { path, maximum, .. }
            | PublicationFsRequest::ReadImmutable { path, maximum } => {
                let bytes = state
                    .files
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| PublicationFsError::Io("Unsafe delivery file".into()))?;
                if bytes.len() > maximum {
                    return Err(PublicationFsError::Io("Oversized delivery file".into()));
                }
                Ok(PublicationFsResponse::Bytes(bytes))
            }
            PublicationFsRequest::WriteDurableJson { path, value, .. } => {
                let mut raw = crate::canonical::canonical_json(&value).into_bytes();
                raw.push(b'\n');
                state.files.insert(path, raw);
                Ok(PublicationFsResponse::Written)
            }
            PublicationFsRequest::PublishVerificationPacket {
                directory,
                bundle,
                request,
                ..
            } => {
                let data = directory.join("candidate.bundle");
                let record = directory.join("request.json");
                if let Some(saved) = state.files.get(&record) {
                    if saved != &request || state.files.get(&data) != Some(&bundle) {
                        return Err(PublicationFsError::Invalid(
                            "CI submission identity conflict".into(),
                        ));
                    }
                } else {
                    if state
                        .files
                        .get(&data)
                        .is_some_and(|saved| !bundle.starts_with(saved))
                    {
                        return Err(PublicationFsError::Invalid(
                            "CI submission identity conflict".into(),
                        ));
                    }
                    state.files.insert(data, bundle);
                    state.files.insert(record, request);
                }
                Ok(PublicationFsResponse::Written)
            }
            PublicationFsRequest::ReadIdentitySnapshot { path, maximum, .. } => {
                let value = state
                    .snapshots
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| PublicationFsError::Io("snapshot not found".into()))?;
                let bytes = crate::canonical::canonical_json(&value).into_bytes();
                if bytes.len() > maximum {
                    return Err(PublicationFsError::Invalid(
                        "Content identity snapshot exceeds its bound".into(),
                    ));
                }
                Ok(PublicationFsResponse::Json(value))
            }
            PublicationFsRequest::PersistIdentitySnapshot {
                path,
                value,
                maximum,
                ..
            } => {
                let mut raw = crate::canonical::canonical_json(&value).into_bytes();
                raw.push(b'\n');
                if raw.len() > maximum {
                    return Err(PublicationFsError::Invalid(
                        "Content identity snapshot exceeds its bound".into(),
                    ));
                }
                if let Some(existing) = state.snapshots.get(&path) {
                    if crate::canonical::canonical_json(existing)
                        != crate::canonical::canonical_json(&value)
                    {
                        return Err(PublicationFsError::Invalid(
                            "Existing verification generation cannot change identity".into(),
                        ));
                    }
                    return Ok(PublicationFsResponse::Written);
                }
                state.snapshots.insert(path, value);
                Ok(PublicationFsResponse::Written)
            }
            PublicationFsRequest::AcquireDirectoryArtifacts { config } => {
                let source = state.artifacts.get(&config.root).ok_or_else(|| {
                    PublicationFsError::Io("artifact directory not seeded".into())
                })?;
                source
                    .acquire()
                    .map(PublicationFsResponse::Manifest)
                    .map_err(PublicationFsError::Io)
            }
        }
    }
}

#[derive(Default, Debug)]
struct FakeStoreState {
    available: bool,
    merge_jobs: VecDeque<Value>,
    delivery_jobs: VecDeque<Value>,
    release_jobs: VecDeque<Value>,
    post_merge_jobs: VecDeque<Value>,
    project_heads: BTreeMap<String, Value>,
    release_candidates: BTreeMap<uuid::Uuid, Value>,
    promoted_builds: BTreeMap<uuid::Uuid, String>,
    source: release_source::SourcePromotions,
    finished: Vec<(String, String, Value)>,
    recorded_evidence: Vec<(Value, Vec<Value>)>,
}

/// In-memory store double implementing `MergeStorePort`, `DeliveryStorePort`,
/// `PostMergeStorePort`, and `StageEvidencePort`.
#[derive(Clone, Debug)]
pub struct FakeStore {
    state: Arc<Mutex<FakeStoreState>>,
}

impl Default for FakeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeStore {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeStoreState {
                available: true,
                ..Default::default()
            })),
        }
    }

    pub fn push_merge_job(&self, job: Value) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .merge_jobs
            .push_back(job);
    }

    pub fn push_delivery_job(&self, job: Value) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .delivery_jobs
            .push_back(job);
    }

    pub fn push_release_job(&self, job: Value) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release_jobs
            .push_back(job);
    }

    pub fn push_post_merge_job(&self, job: Value) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .post_merge_jobs
            .push_back(job);
    }

    pub fn finished_records(&self) -> Vec<(String, String, Value)> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished
            .clone()
    }

    pub fn recorded_evidence_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded_evidence
            .len()
    }
}

impl MergeStorePort for FakeStore {
    fn merge_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .merge_jobs
            .pop_front())
    }

    fn merge_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn merge_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError> {
        Ok(json!({ "job": job, "intent": intent }))
    }

    fn merge_observed_base(&self, job: &Value, observed: &str) -> Result<bool, ProviderError> {
        if job["intent"]["expected_main"].as_str() != Some(observed) {
            return Ok(false);
        }
        self.state.lock().unwrap_or_else(|p| p.into_inner()).finished.push((
            "merge".into(), "observed_base".into(),
            json!({"merge_id": job["merge_id"], "lease_token": job["lease_token"], "observed": observed}),
        ));
        Ok(true)
    }

    fn merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
    ) -> Result<Value, ProviderError> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished
            .push(("merge".into(), status.into(), receipt.clone()));
        Ok(json!({ "job": job, "status": status, "receipt": receipt }))
    }

    fn native_merge_failure(
        &self,
        job: &Value,
        outcome: &Value,
    ) -> Result<Value, NativeMergeFailureError> {
        Ok(json!({ "job": job, "outcome": outcome }))
    }
}

impl DeliveryStorePort for FakeStore {
    fn delivery_available(&self, _owner: &str) -> Result<bool, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .available)
    }

    fn delivery_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .delivery_jobs
            .pop_front())
    }

    fn delivery_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_start_allowed(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_checkpoint(&self, _job: &Value, _request: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_finish(
        &self,
        _job: &Value,
        status: &str,
        receipt: &Value,
        _summary: &str,
    ) -> Result<bool, ProviderError> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished
            .push(("delivery".into(), status.into(), receipt.clone()));
        Ok(true)
    }

    fn delivery_project_head(&self, project_alias: &str) -> Result<Option<Value>, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .project_heads
            .get(project_alias)
            .cloned())
    }

    fn delivery_observe(
        &self,
        project_alias: &str,
        repository: &str,
        commit_sha: &str,
        tree_sha: &str,
        _expected_previous_commit: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let prior = state.project_heads.get(project_alias);
        let verification = prior
            .filter(|head| head["commit_sha"] == commit_sha && head["tree_sha"] == tree_sha)
            .and_then(|head| head["verification_id"].as_str())
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let entry = json!({"project_alias":project_alias,"repository":repository,"due":prior.is_some_and(|h| h["due"]==true),"commit_sha":commit_sha,
            "tree_sha":tree_sha,"verification_id":verification,"candidate_due":verification.is_some_and(|id| !state.release_candidates.contains_key(&id)),
            "release_build_due":verification.is_some_and(|id| !state.promoted_builds.contains_key(&id)) || state.release_candidates.iter().any(|(id,c)|c["project"]==project_alias && c["repository"]==repository && !state.promoted_builds.contains_key(id))});
        state
            .project_heads
            .insert(project_alias.to_string(), entry.clone());
        Ok(entry)
    }

    fn record_release_candidate(
        &self,
        observation: crate::publication::delivery_stores::ObservedReleaseCandidate<'_>,
    ) -> Result<bool, ProviderError> {
        let mut state = self.state.lock().unwrap();
        if state
            .project_heads
            .get(observation.project)
            .is_none_or(|head| {
                head["commit_sha"] != observation.commit || head["tree_sha"] != observation.tree
            })
        {
            return Ok(false);
        }
        state.release_candidates.entry(observation.verification).or_insert_with(|| json!({"project":observation.project,"repository":observation.repository,"commit":observation.commit,"tree":observation.tree,"release":observation.release_baseline}));
        Ok(true)
    }
    fn observe_release_head(
        &self,
        project: &str,
        repository: &str,
        promoted: &str,
        on_main: bool,
    ) -> Result<bool, ProviderError> {
        Ok(self.observe_source(project, repository, promoted, on_main))
    }
    fn next_release_ref(
        &self,
        project: &str,
        repo: &str,
    ) -> Result<Option<ReleaseRefTarget>, ProviderError> {
        Ok(self.next_source(project, repo))
    }
    fn claim_release_ref(&self, attempt: &ReleaseRefAttempt<'_>) -> Result<bool, ProviderError> {
        Ok(self.claim_source(attempt))
    }
    fn finish_release_ref(
        &self,
        attempt: &ReleaseRefAttempt<'_>,
        observed: Option<&str>,
        outcome: ReleaseRefOutcome,
    ) -> Result<bool, ProviderError> {
        Ok(self.finish_source(attempt, observed, outcome))
    }
    fn delivery_release_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release_jobs
            .pop_front())
    }

    fn delivery_release_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_release_start_allowed(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_release_checkpoint(
        &self,
        _job: &Value,
        _plan: &Value,
    ) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn delivery_release_finish(
        &self,
        _job: &Value,
        status: &str,
        receipt: &Value,
        _summary: &str,
    ) -> Result<bool, ProviderError> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished
            .push(("release".into(), status.into(), receipt.clone()));
        Ok(true)
    }
}

impl PostMergeStorePort for FakeStore {
    fn post_merge_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .post_merge_jobs
            .pop_front())
    }

    fn post_merge_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn post_merge_start_allowed(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn post_merge_checkpoint(&self, _job: &Value, _request: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }

    fn post_merge_finish(
        &self,
        _job: &Value,
        status: &str,
        receipt: &Value,
        _summary: &str,
    ) -> Result<bool, ProviderError> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finished
            .push(("post_merge".into(), status.into(), receipt.clone()));
        Ok(true)
    }
}

impl StageEvidencePort for FakeStore {
    fn record_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, ProviderError> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded_evidence
            .push((evidence.clone(), chunks.to_vec()));
        Ok(json!({ "recorded": true, "chunks": chunks.len() }))
    }
}

/// Seed data for constructing in-memory publication doubles.
#[derive(Clone, Debug, Default)]
pub struct MemorySeed {
    pub exec: StubExec,
    pub fs: MemoryPublicationFs,
    pub store: FakeStore,
}

/// Repeatable `Factory` for the in-memory publication store.
#[derive(Clone, Debug)]
pub struct MemoryStoreFactory {
    store: FakeStore,
}

impl Factory<Arc<FakeStore>> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<Arc<FakeStore>, Self::Error> {
        Ok(Arc::new(self.store.clone()))
    }
}

/// Repeatable `Factory` for the in-memory `StubExec` process `IoClient`.
#[derive(Clone, Debug)]
pub struct MemoryExecFactory {
    exec: StubExec,
}

impl Factory<StubExec> for MemoryExecFactory {
    type Error = BootError;

    fn create(&self) -> Result<StubExec, Self::Error> {
        Ok(self.exec.clone())
    }
}

/// Repeatable `Factory` for the in-memory `MemoryPublicationFs` `IoClient`.
#[derive(Clone, Debug)]
pub struct MemoryFsFactory {
    fs: MemoryPublicationFs,
}

impl Factory<MemoryPublicationFs> for MemoryFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<MemoryPublicationFs, Self::Error> {
        Ok(self.fs.clone())
    }
}

/// Cohesive factory bundle providing the upstream doubles needed by
/// `crate::publication::boot::register` in host/BDD tests.
#[derive(Clone, Debug)]
pub struct MemoryFactories {
    pub process_exec: MemoryExecFactory,
    pub store: MemoryStoreFactory,
    pub fs: MemoryFsFactory,
}

/// Stage an in-memory replacement for `STORE_BINDING` (`forge.work_publication.store`)
/// with `requires: &[]`, matching the production `forge-postgres` binding constant.
pub fn register_store(seed: FakeStore) -> Result<PreparedGroup<MemoryStoreFactory>, BootError> {
    PreparedGroup::new(
        MEMORY_STORE_GROUP_ID,
        &[STORE_BINDING],
        &[],
        MemoryStoreFactory { store: seed },
    )
    .map_err(BootError::Registration)
}

/// Stage all upstream in-memory doubles (`process_exec`, `store`, and
/// `jenkins.client`) so `crate::publication::boot::register(config)` can
/// freeze and execute end-to-end without PostgreSQL, Jenkins, or OS subprocesses.
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_UPSTREAM_GROUP_ID,
        &[PROCESS_EXEC_BINDING, STORE_BINDING, JENKINS_CLIENT_BINDING],
        &[],
        MemoryFactories {
            process_exec: MemoryExecFactory { exec: seed.exec },
            store: MemoryStoreFactory { store: seed.store },
            fs: MemoryFsFactory { fs: seed.fs },
        },
    )
    .map_err(BootError::Registration)
}

#[path = "memory/release_source.rs"]
mod release_source;

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory/release_fixture.rs"]
mod release_fixture;
