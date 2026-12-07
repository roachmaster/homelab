//! In-memory test doubles for `forge-ci-common::boot`.

use crate::boot::{
    BootError, DispatchIoRequest, DispatchIoResponse, JenkinsFsRequest, JenkinsFsResponse,
    STORE_BINDING,
};
use crate::client::{HttpRequest, HttpResponse, TransportError};
use crate::emitter::{DispatchConnection, JenkinsEmitterError};
use crate::events::{
    JenkinsDeliveryRecord, JenkinsEventEmit, JenkinsEventKind, JenkinsEventRecord,
};
use crate::store::{JenkinsListener, JenkinsStoreError, JenkinsStorePort};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.jenkins.memory";

/// In-memory HTTP transport `IoClient` double for `forge_ci_common::Client`.
#[derive(Clone, Debug)]
pub struct StubTransport {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl StubTransport {
    pub fn json(status: u16, body: &str, jenkins_version: Option<&str>) -> Self {
        let mut headers = BTreeMap::new();
        if let Some(version) = jenkins_version {
            headers.insert("x-jenkins".to_string(), version.to_string());
        }
        Self {
            status,
            headers,
            body: body.as_bytes().to_vec(),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

impl Default for StubTransport {
    fn default() -> Self {
        Self::json(
            200,
            r#"{"useSecurity":true,"numExecutors":1}"#,
            Some("2.492"),
        )
    }
}

impl IoClient for StubTransport {
    type Request = HttpRequest;
    type Response = HttpResponse;
    type Error = TransportError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        Ok(HttpResponse {
            status: self.status,
            headers: self.headers.clone(),
            body: self.body.clone(),
        })
    }
}

type RecordedPosts = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// In-memory loopback dispatch connection implementing both `DispatchConnection`
/// and `IoClient<Request = DispatchIoRequest, Response = DispatchIoResponse>`.
#[derive(Clone, Debug)]
pub struct StubConnection {
    status: i64,
    body: Vec<u8>,
    posts: RecordedPosts,
}

impl StubConnection {
    pub fn ok(status: i64, body: &[u8]) -> Self {
        Self {
            status,
            body: body.to_vec(),
            posts: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn post_count(&self) -> usize {
        self.posts.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

impl Default for StubConnection {
    fn default() -> Self {
        Self::ok(200, b"{}")
    }
}

impl DispatchConnection for StubConnection {
    fn post(
        &mut self,
        path: &str,
        body: &[u8],
        _headers: &[(String, String)],
    ) -> Result<(i64, Vec<u8>), JenkinsEmitterError> {
        self.posts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((path.to_string(), body.to_vec()));
        Ok((self.status, self.body.clone()))
    }
}

impl IoClient for StubConnection {
    type Request = DispatchIoRequest;
    type Response = DispatchIoResponse;
    type Error = JenkinsEmitterError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.posts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((request.path, request.body));
        Ok(DispatchIoResponse {
            status: self.status,
            body: self.body.clone(),
        })
    }
}

/// In-memory filesystem double for `JenkinsFsRequest`.
#[derive(Clone, Default, Debug)]
pub struct MemoryJenkinsFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryJenkinsFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), bytes.into());
    }
}

impl IoClient for MemoryJenkinsFs {
    type Request = JenkinsFsRequest;
    type Response = JenkinsFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            JenkinsFsRequest::ReadFile(path) => self
                .files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&path)
                .cloned()
                .map(JenkinsFsResponse::Bytes)
                .ok_or_else(|| BootError::Construction(format!("missing {}", path.display()))),
        }
    }
}

/// In-memory `JenkinsListener` returning a scripted signal flag.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeListener {
    pub signaled: bool,
}

impl JenkinsListener for FakeListener {
    fn wait_for_signal(&mut self, _timeout_seconds: f64, _stop: Option<&AtomicBool>) -> bool {
        self.signaled
    }
}

/// In-memory `JenkinsStorePort` double recording emitted events and observations.
#[derive(Clone, Debug)]
pub struct FakeStore {
    owner: String,
    emitted: Arc<Mutex<Vec<Value>>>,
}

impl Default for FakeStore {
    fn default() -> Self {
        Self::new("leonardo")
    }
}

impl FakeStore {
    pub fn new(owner: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            emitted: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn emitted_count(&self) -> usize {
        self.emitted.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

impl JenkinsStorePort for FakeStore {
    fn owner(&self) -> &str {
        &self.owner
    }

    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        let payload = event.semantic_payload();
        self.emitted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(payload.clone());
        Ok(json!({ "accepted": true, "event": payload }))
    }

    fn list_events(
        &mut self,
        _project_alias: &str,
        _after_sequence: i64,
        _limit: i64,
        _job_name: Option<&str>,
        _event_kind: Option<JenkinsEventKind>,
        _commit_sha: Option<&str>,
    ) -> Result<Value, JenkinsStoreError> {
        let events = self
            .emitted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        Ok(json!({ "events": events }))
    }

    fn get_event(
        &mut self,
        _project_alias: &str,
        _event_id: &str,
    ) -> Result<Value, JenkinsStoreError> {
        Err(JenkinsStoreError::rejected(404, "not_found"))
    }

    fn list_deliveries(
        &mut self,
        _project_alias: &str,
        _consumer_name: Option<&str>,
        _status: Option<&str>,
        _after_sequence: i64,
        _after_consumer: Option<&str>,
        _limit: i64,
    ) -> Result<Value, JenkinsStoreError> {
        Ok(json!({ "deliveries": [] }))
    }

    fn claim_next(
        &mut self,
        _consumer_names: &[String],
        _worker_id: &str,
        _lease_seconds: Option<i64>,
    ) -> Result<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>, JenkinsStoreError> {
        Ok(None)
    }

    fn renew_lease(
        &mut self,
        _delivery_row_id: &str,
        _lease_token: &str,
        _lease_seconds: Option<i64>,
    ) -> Result<bool, JenkinsStoreError> {
        Ok(true)
    }

    fn complete_delivery(
        &mut self,
        _delivery_row_id: &str,
        _lease_token: &str,
        _receipt_digest: &str,
    ) -> Result<bool, JenkinsStoreError> {
        Ok(true)
    }

    fn fail_delivery(
        &mut self,
        _delivery_row_id: &str,
        _lease_token: &str,
        _error_message: &str,
        _retryable: bool,
        _backoff_seconds: Option<i64>,
        _max_backoff_seconds: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        Ok(None)
    }

    fn upsert_observation(
        &mut self,
        _event: &JenkinsEventRecord,
    ) -> Result<Value, JenkinsStoreError> {
        Ok(json!({ "updated": true }))
    }

    fn get_observation(
        &mut self,
        _project_alias: &str,
        _jenkins_instance: &str,
        _job_name: &str,
        _observation_key: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        Ok(None)
    }

    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(FakeListener::default()))
    }
}

/// Seed data for `forge-ci-common` in-memory store double.
#[derive(Clone, Debug, Default)]
pub struct MemorySeed {
    pub store: FakeStore,
}

#[derive(Clone, Debug)]
pub struct MemoryStoreFactory {
    store: FakeStore,
}

impl Factory<FakeStore> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<FakeStore, Self::Error> {
        Ok(self.store.clone())
    }
}

/// Stage the in-memory `forge.jenkins.store` replacement (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryStoreFactory>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[STORE_BINDING],
        &[],
        MemoryStoreFactory { store: seed.store },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
#[path = "offline_memory_tests.rs"]
mod offline_memory_tests;
