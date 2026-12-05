//! Narrow `IoClient` ports and bounded CLI-backed / TCP-backed implementations.

use crate::config::{HelmConfig, K3sConfig};
use crate::error::K8sError;
use crate::helm::args::build_helm_process_request;
use crate::k3s::args::build_k3s_process_request;
use crate::validation::validate_safe_token;
use forge_clients::process::{ProcessOps, ProcessResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Output formatting requested from `kubectl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KubectlOutput {
    Json,
    Wide,
    Yaml,
    Name,
}

impl KubectlOutput {
    pub fn as_flag_value(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Wide => "wide",
            Self::Yaml => "yaml",
            Self::Name => "name",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostService {
    Ci,
    Mcp,
    SourceAgent,
}

impl HostService {
    pub(crate) fn unit(self) -> &'static str {
        match self {
            Self::Ci => "forge-ci-service.service",
            Self::Mcp => "homelab-mcp.service",
            Self::SourceAgent => "homelab-agent.service",
        }
    }
}

/// Typed requests executed through the `k3s` / `kubectl` CLI port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum K3sRequest {
    Hostname,
    StopHostPostgresClients,
    ControlHostService {
        service: HostService,
        enabled: bool,
    },
    RuntimeMainCommit,
    RuntimeReleaseMain,
    RuntimeReleaseHead,
    RuntimeReleaseAncestor {
        ancestor: String,
        candidate: String,
    },
    RuntimeReleaseAdvance {
        commit: String,
    },
    InstallRuntimeBinary {
        artifact: PathBuf,
        destination: PathBuf,
    },
    ReadPostgresManagerCredentials,
    ReadJetStreamAdmin,
    DeletePostgresManagerDraft {
        uid: String,
        resource_version: String,
        volume_claim_uid: Option<String>,
    },
    TcpForwardUnit(crate::tcp_forward::UnitAction),
    FenceHostPostgresSource,
    RestoreHostPostgresArchive(Vec<u8>),
    HostPostgresDump {
        globals: bool,
    },
    HostPostgresQuery {
        database: String,
        sql: Vec<u8>,
    },
    K3sVersion,
    SystemctlEnableAndStart {
        service: String,
    },
    SystemctlStatus {
        service: String,
    },
    JournalTail {
        service: String,
        lines: u32,
    },
    KubectlVersion,
    KubectlCurrentContext,
    KubectlGet {
        resource: String,
        namespace: Option<String>,
        all_namespaces: bool,
        selector: Option<String>,
        output: Option<KubectlOutput>,
    },
    KubectlCreateNamespace {
        namespace: String,
        dry_run_client: bool,
    },
    CreateRuntimeSmokeNamespace {
        namespace: String,
    },
    DeleteRuntimeSmokeNamespace {
        namespace: String,
        uid: String,
    },
    KubectlApplyManifest {
        manifest_yaml: String,
    },
    KubectlDeleteNamespace {
        namespace: String,
        wait: bool,
        timeout_secs: u64,
    },
    KubectlWait {
        namespace: String,
        target: String,
        condition: String,
        timeout_secs: u64,
    },
    BuildBaseImage {
        from: String,
        image: String,
        workdir: String,
        recipe: crate::base_image::ImageRecipe,
        stage: PathBuf,
    },
    ExportBaseImage {
        image: String,
        stage: PathBuf,
    },
    ReadOciEntry {
        archive: PathBuf,
        entry: String,
    },
    PublishOciArchive {
        from: PathBuf,
        to: PathBuf,
    },
    ImportOciArchive {
        archive: PathBuf,
    },
    ListLocalOciImages,
    PinLocalOciImage {
        source: String,
        reference: String,
    },
    WorkloadLogs {
        namespace: String,
        release: String,
        container: String,
        target: WorkloadLogTarget,
        tail_lines: u32,
    },
    /// Confirm the installed admission policies using the supervisor's own identity and server dry runs.
    WorkspaceAdmissionSmoke {
        pod: String,
    },
    AgentSmokeExec {
        agent: crate::agent_smoke::Agent,
        probe: crate::agent_smoke::Probe,
    },
    PostgresSchema {
        database: String,
        pod: String,
        sql: Vec<u8>,
    },
    PostgresSql {
        database: String,
        sql: Vec<u8>,
    },
    FetchUrl {
        url: String,
    },
    RunK3sInstaller {
        installer_path: PathBuf,
        version: Option<String>,
        write_kubeconfig_mode: String,
        node_name: String,
    },
    AptUpdate,
    AptInstall {
        packages: Vec<String>,
    },
    GpgDearmor {
        armored_key: Vec<u8>,
    },
    WritePrivilegedFile {
        path: PathBuf,
        content: Vec<u8>,
    },
}

/// Controller type for a bounded workload log read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkloadLogTarget {
    Deployment,
    Job,
    Pod,
}

/// Bounded response returned from a `K3sRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K3sResponse {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl K3sResponse {
    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Distinguishes local chart inspection, server preflight, and release creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelmInstallMode {
    Inspect,
    Preflight,
    Apply,
}

/// Typed requests executed through the `helm` CLI port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelmRequest {
    Version,
    RepoAdd {
        name: String,
        url: String,
        workspace: PathBuf,
    },
    SearchRepo {
        chart: String,
        workspace: PathBuf,
    },
    Pull {
        chart: String,
        version: String,
        workspace: PathBuf,
    },
    ShowValues {
        chart: PathBuf,
    },
    Install {
        release: String,
        chart: PathBuf,
        namespace: String,
        values_file: Option<PathBuf>,
        mode: HelmInstallMode,
    },
    Lint {
        chart_dir: PathBuf,
        values_files: Vec<PathBuf>,
    },
    Template {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values_files: Vec<PathBuf>,
        set_values: BTreeMap<String, String>,
        set_string_values: BTreeMap<String, String>,
    },
    UpgradeInstall {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values_files: Vec<PathBuf>,
        set_values: BTreeMap<String, String>,
        set_string_values: BTreeMap<String, String>,
        dry_run: bool,
        atomic: bool,
        wait: bool,
        timeout_secs: u64,
        create_namespace: bool,
    },
    /// Render the embedded chart under the same protected-root policy as its apply.
    RuntimeSmokeTemplate {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values: BTreeMap<String, String>,
    },
    RuntimeSmokeUpgrade {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values: BTreeMap<String, String>,
        dry_run: bool,
    },
    Uninstall {
        release: String,
        namespace: String,
        ignore_not_found: bool,
        wait: bool,
        timeout_secs: u64,
    },
    Status {
        release: String,
        namespace: String,
    },
    List {
        namespace: String,
    },
}

/// Bounded response returned from a `HelmRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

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

/// Production CLI-backed `k3s` / `kubectl` client built over [`ProcessOps`].
#[derive(Clone)]
pub struct CliK3sClient {
    config: K3sConfig,
    proc: Arc<dyn ProcessOps>,
}

impl std::fmt::Debug for CliK3sClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CliK3sClient")
            .field("node_name", &self.config.node_name)
            .finish_non_exhaustive()
    }
}

impl CliK3sClient {
    pub fn new(config: K3sConfig, proc: Arc<dyn ProcessOps>) -> Self {
        Self { config, proc }
    }

    pub fn config(&self) -> &K3sConfig {
        &self.config
    }
}

impl IoClient for CliK3sClient {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let proc_req = build_k3s_process_request(&self.config, &request)?;
        let resp = self.proc.execute(proc_req)?;
        Ok(K3sResponse {
            exit_code: process_exit_code(&resp),
            stdout: resp.stdout,
            stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
        })
    }
}

/// Production CLI-backed `helm` client built over [`ProcessOps`].
#[derive(Clone)]
pub struct CliHelmClient {
    config: HelmConfig,
    proc: Arc<dyn ProcessOps>,
}

impl std::fmt::Debug for CliHelmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CliHelmClient")
            .field("chart_root", &self.config.chart_root)
            .finish_non_exhaustive()
    }
}

impl CliHelmClient {
    pub fn new(config: HelmConfig, proc: Arc<dyn ProcessOps>) -> Self {
        Self { config, proc }
    }

    pub fn config(&self) -> &HelmConfig {
        &self.config
    }
}

impl IoClient for CliHelmClient {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let proc_req = build_helm_process_request(&self.config, &request)?;
        let resp = self.proc.execute(proc_req)?;
        Ok(HelmResponse {
            exit_code: process_exit_code(&resp),
            stdout: String::from_utf8_lossy(&resp.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
        })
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
