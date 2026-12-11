//! Typed `k3s` / `kubectl` CLI port and the production process-backed client.

use super::process_exit_code;
use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::k3s::args::build_k3s_process_request;
use forge_clients::process::ProcessOps;
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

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

/// Which subprocess budget a schema `psql` invocation uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostgresSchemaBudget {
    /// Provision, preflight, and migrate. Bounded by `command_timeout_secs`.
    Mutate,
    /// A post-commit verify phase. Bounded by the catalogue-sized verify budget.
    /// `scripts` is the number of SQL files inlined into the phase.
    Verify { scripts: u32 },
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
        budget: PostgresSchemaBudget,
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
