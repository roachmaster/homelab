//! In-memory test doubles for `forge-ci-common::boot`.

use crate::boot::{
    BootError, DispatchIoRequest, DispatchIoResponse, JenkinsFsRequest, JenkinsFsResponse,
    STORE_BINDING,
};
use crate::client::{HttpRequest, HttpResponse, TransportError};
use crate::emitter::{DispatchConnection, JenkinsEmitterError};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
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

/// Seed data for `forge-ci-common` in-memory store double.
#[derive(Clone, Debug, Default)]
pub struct MemorySeed;

#[derive(Clone, Debug, Default)]
pub struct MemoryStoreFactory;

impl Factory<()> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Stage the in-memory `forge.jenkins.store` replacement (`requires: &[]`).
pub fn register(_seed: MemorySeed) -> Result<PreparedGroup<MemoryStoreFactory>, BootError> {
    PreparedGroup::new(MEMORY_GROUP_ID, &[STORE_BINDING], &[], MemoryStoreFactory)
        .map_err(BootError::Registration)
}

#[cfg(test)]
#[path = "offline_memory_tests.rs"]
mod offline_memory_tests;
