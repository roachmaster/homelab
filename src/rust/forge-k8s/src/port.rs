//! Narrow `IoClient` ports and bounded CLI-backed / TCP-backed implementations.

use crate::error::K8sError;
use crate::validation::validate_safe_token;
use forge_clients::process::ProcessResponse;
use forge_core::io_client::IoClient;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

mod helm;
mod k3s;

pub use helm::{CliHelmClient, HelmInstallMode, HelmRequest, HelmResponse};
pub use k3s::{
    CliK3sClient, HostService, K3sRequest, K3sResponse, KubectlOutput, WorkloadLogTarget,
};

/// Bounded HTTP health/endpoint probe request used by `LiveK3sSmokeTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpProbeRequest {
    pub host: String,
    pub port: u16,
    pub path: String,
    pub timeout_ms: u64,
}

/// Response returned from an `HttpProbeRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpProbeResponse {
    pub status_code: u16,
    pub body: String,
}

/// Sleep abstraction so readiness polling uses real sleeps in production and no-op in tests.
pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration);
}

/// Production sleeper delegating to `std::thread::sleep`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdSleeper;

impl Sleeper for StdSleeper {
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Zero-wait sleeper for deterministic offline component tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSleeper;

impl Sleeper for NoopSleeper {
    fn sleep(&self, _duration: Duration) {}
}

fn process_exit_code(resp: &ProcessResponse) -> i32 {
    match resp.status {
        forge_clients::process::ExitStatus::Exited(code) => code,
        forge_clients::process::ExitStatus::Signaled(sig) => 128 + sig,
    }
}

const MAX_HTTP_PROBE_BYTES: usize = 256 * 1024;

/// Bounded plain-HTTP/1.1 GET probe client over `std::net::TcpStream`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TcpHttpProbeClient;

impl TcpHttpProbeClient {
    pub fn new() -> Self {
        Self
    }
}

fn validate_http_probe(req: &HttpProbeRequest) -> Result<(), K8sError> {
    validate_safe_token("http.host", &req.host)?;
    if req.port == 0 {
        return Err(K8sError::Validation("http.port must be non-zero".into()));
    }
    if !req.path.starts_with('/')
        || req
            .path
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\0')
    {
        return Err(K8sError::Validation(format!(
            "http.path `{}` must start with `/` without whitespace or control chars",
            req.path
        )));
    }
    if req.timeout_ms == 0 || req.timeout_ms > 60_000 {
        return Err(K8sError::Validation(
            "http.timeout_ms must be between 1 and 60000".into(),
        ));
    }
    Ok(())
}

impl IoClient for TcpHttpProbeClient {
    type Request = HttpProbeRequest;
    type Response = HttpProbeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        validate_http_probe(&request)?;
        let timeout = Duration::from_millis(request.timeout_ms);
        let addr: SocketAddr = (request.host.as_str(), request.port)
            .to_socket_addrs()
            .map_err(|e| {
                K8sError::HttpProbe(format!("resolve {}:{}: {e}", request.host, request.port))
            })?
            .next()
            .ok_or_else(|| {
                K8sError::HttpProbe(format!(
                    "no socket address for {}:{}",
                    request.host, request.port
                ))
            })?;
        let mut stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| K8sError::HttpProbe(format!("connect {addr}: {e}")))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| K8sError::HttpProbe(format!("set_read_timeout: {e}")))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| K8sError::HttpProbe(format!("set_write_timeout: {e}")))?;

        let raw_req = format!(
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
            request.path, request.host, request.port
        );
        stream
            .write_all(raw_req.as_bytes())
            .map_err(|e| K8sError::HttpProbe(format!("write HTTP GET: {e}")))?;

        let mut buf = Vec::new();
        stream
            .take(MAX_HTTP_PROBE_BYTES as u64)
            .read_to_end(&mut buf)
            .map_err(|e| K8sError::HttpProbe(format!("read HTTP response: {e}")))?;
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = text
            .split_once("\r\n\r\n")
            .ok_or_else(|| K8sError::HttpProbe("malformed HTTP response headers".into()))?;
        let status_line = head
            .lines()
            .next()
            .ok_or_else(|| K8sError::HttpProbe("empty HTTP status line".into()))?;
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| K8sError::HttpProbe(format!("invalid status line: {status_line}")))?;
        Ok(HttpProbeResponse {
            status_code,
            body: body.to_string(),
        })
    }
}

/// Scripted in-memory `HttpProbeRequest` double for Tier 2 smoke tests.
#[derive(Clone, Default, Debug)]
pub struct MemoryHttpProbeClient {
    state: Arc<std::sync::Mutex<MemoryHttpState>>,
}

#[derive(Default, Debug)]
struct MemoryHttpState {
    queue: std::collections::VecDeque<Result<HttpProbeResponse, K8sError>>,
    recorded: Vec<HttpProbeRequest>,
}

impl MemoryHttpProbeClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_ok(&self, status_code: u16, body: impl Into<String>) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back(Ok(HttpProbeResponse {
                status_code,
                body: body.into(),
            }));
    }

    pub fn push_error(&self, err: K8sError) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back(Err(err));
    }

    pub fn recorded_requests(&self) -> Vec<HttpProbeRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded
            .clone()
    }
}

impl IoClient for MemoryHttpProbeClient {
    type Request = HttpProbeRequest;
    type Response = HttpProbeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        validate_http_probe(&request)?;
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.recorded.push(request.clone());
        guard.queue.pop_front().ok_or_else(|| {
            K8sError::HttpProbe(format!(
                "MemoryHttpProbeClient exhausted for {}:{}{}",
                request.host, request.port, request.path
            ))
        })?
    }
}
