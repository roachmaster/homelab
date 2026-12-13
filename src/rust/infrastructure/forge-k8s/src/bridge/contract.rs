//! Route keys, typed payloads, and bridge collaborator state.

use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use forge_clients::fs::FsOps;
use forge_core::bridge::DuplicateRoute;
use forge_core::ingress::{HeaderError, Payload};
use serde::{Deserialize, Serialize};

use crate::agent_smoke;
use crate::base_image;
use crate::config::K8sConfig;
use crate::helm::parse::HelmReleaseStatus;
use crate::helm::postgres::PostgresReport;
use crate::helm::tasks::{
    HelmStatusInput, HelmTemplateInput, HelmTemplateReport, HelmUninstallInput,
    HelmUninstallReport, HelmUpgradeInstallInput, HelmUpgradeInstallReport,
};
use crate::k3s::postgres_sql::{PostgresRenderReport, PostgresSqlReport};
use crate::k3s::schema_pipeline::{SchemaAction, SchemaReport};
use crate::k3s::tasks::{
    HelmInstallCliInput, HelmInstallCliReport, K3sInstallInput, K3sInstallReport,
    K3sKubeconfigInput, K3sKubeconfigReport, K3sNamespacesInput, K3sNamespacesReport,
    K3sResourcesReport, K3sStatusReport,
};
use crate::load_balancer;
use crate::mcp_release::{TunnelInput, TunnelReport, Verifiers};
use crate::port::{Sleeper, StdSleeper};
use crate::verify::contract::{HelmContractCheckInput, HelmContractReport};
use crate::verify::health::{HelmServiceHealthInput, HelmServiceHealthReport};
use crate::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeReport};

pub const CONTRACT_VERSION: u16 = 1;
pub const EPHEMERAL_SMOKE_PREFIX: &str = "forge-hello-smoke-";

pub const ROUTE_K3S_STATUS: &str = "k3s.status";
pub const ROUTE_K3S_RESOURCES: &str = "k3s.resources";
pub const ROUTE_K3S_NAMESPACES: &str = "k3s.namespaces";
pub const ROUTE_K3S_KUBECONFIG: &str = "k3s.kubeconfig";
pub const ROUTE_K3S_INSTALL: &str = "k3s.install";
pub const ROUTE_JETSTREAM_CONFIGURE: &str = "k3s.jetstream_configure";
pub const ROUTE_ORCHESTRATOR_DLQ_LIST: &str = "k3s.orchestrator_dlq_list";
pub const ROUTE_HELM_INSTALL_CLI: &str = "helm.install_cli";
pub const ROUTE_POSTGRES_PLAN: &str = "helm.postgres_plan";
pub const ROUTE_POSTGRES_INSTALL: &str = "helm.postgres_install";
pub const ROUTE_POSTGRES_RENDER: &str = "k3s.postgres_render";
pub const ROUTE_POSTGRES_SCHEMA_PREVIEW: &str = "k3s.postgres_schema_preview";
pub const ROUTE_POSTGRES_SCHEMA_APPLY: &str = "k3s.postgres_schema_apply";
pub const ROUTE_RUNTIME_RELEASE_PROMOTE: &str = "runtime.release_promote";
pub const ROUTE_RUNTIME_RELEASE_STAGE: &str = "runtime.release_stage";
pub const ROUTE_RUNTIME_RELEASE_VERIFY_CI: &str = "runtime.release_verify_ci";
pub const ROUTE_POSTGRES_MANAGER_CLEAN: &str = "postgres.manager_clean_draft";
pub const ROUTE_POSTGRES_MANAGER_CREDENTIALS: &str = "postgres.manager_credentials";
pub const ROUTE_TCP_FORWARD_PLAN: &str = "postgres.tcp_forward_plan";
pub const ROUTE_TCP_FORWARD_APPLY: &str = "postgres.tcp_forward_apply";
pub const ROUTE_POSTGRES_HOST_FENCE: &str = "postgres.host_fence";
pub const ROUTE_POSTGRES_HOST_MIGRATE: &str = "postgres.host_migrate";
pub const ROUTE_POSTGRES_HOST_CLIENTS_STOP: &str = "postgres.host_clients_stop";
pub const ROUTE_HOST_SERVICE_CONTROL: &str = "k3s.host_service_control";
pub const ROUTE_POSTGRES_SQL: &str = "k3s.postgres_sql";
pub const ROUTE_REMOVE_FIXTURE: &str = "k3s.remove_fixture";
pub const ROUTE_MCP_VERIFY_SECRET: &str = "k3s.mcp_verifier_secret";
pub const ROUTE_BASE_IMAGE_PLAN: &str = "k3s.base_image_plan";
pub const ROUTE_BASE_IMAGE_BUILD: &str = "k3s.base_image_build";
pub const ROUTE_BASE_IMAGE_IMPORT: &str = "k3s.base_image_import";
pub const ROUTE_WORKLOAD_LOGS: &str = "k3s.workload_logs";
pub const ROUTE_AGENT_SMOKE_CHECK: &str = "k3s.agent_smoke_check";
pub const ROUTE_LOAD_BALANCER_PLAN: &str = "k3s.load_balancer_plan";
pub const ROUTE_TUNNEL_PLAN: &str = "cloudflare.tunnel_origin_plan";
pub const ROUTE_TUNNEL_APPLY: &str = "cloudflare.tunnel_origin_apply";
pub const ROUTE_HELM_TEMPLATE: &str = "helm.template";
pub const ROUTE_HELM_UPGRADE_INSTALL: &str = "helm.upgrade_install";
pub const ROUTE_HELM_UNINSTALL: &str = "helm.uninstall";
pub const ROUTE_HELM_STATUS: &str = "helm.status";
pub const ROUTE_HELM_CONTRACT_CHECK: &str = "helm.contract_check";
pub const ROUTE_K3S_SERVICE_HEALTH: &str = "k3s.service_health";
pub const ROUTE_K3S_LIVE_SMOKE: &str = "k3s.live_smoke";
pub const ROUTE_MAC_NODE_VALIDATE_CONFIG: &str = "k3s.mac_node_validate_config";

/// Finite variant tag verified against the registered [`RouteKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K8sKind {
    ConfigureJetStream,
    OrchestratorDlqList,
    ControlHostService,
    K3sStatus,
    K3sResources,
    K3sNamespaces,
    K3sKubeconfig,
    K3sInstall,
    HelmInstallCli,
    HelmTemplate,
    RemoveFixture,
    McpVerifierSecret,
    BaseImagePlan,
    BaseImageBuild,
    BaseImageImport,
    WorkloadLogs,
    AgentSmokeCheck,
    LoadBalancerPlan,
    TunnelPlan,
    TunnelApply,
    PostgresPlan,
    PostgresInstall,
    PostgresRender,
    PostgresSql,
    StopHostPostgresClients,
    MigrateHostPostgres,
    PostgresManagerCredentials,
    RuntimeReleaseStage,
    RuntimeReleasePromote,
    RuntimeReleaseVerifyCi,
    CleanPostgresManagerDraft,
    TcpForwardPlan,
    TcpForwardApply,
    FenceHostPostgresSource,
    PostgresSchemaPreview,
    PostgresSchemaApply,
    HelmUpgradeInstall,
    HelmUninstall,
    HelmStatus,
    HelmContractCheck,
    K3sServiceHealth,
    K3sLiveSmoke,
    MacNodeValidateConfig,
}

/// Typed dispatch payload routed across the `forge-k8s` [`Bridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum K8sPayload {
    ConfigureJetStream(PathBuf),
    OrchestratorDlqList(usize),
    ControlHostService {
        service: crate::port::HostService,
        enabled: bool,
    },
    K3sStatus,
    K3sResources,
    K3sNamespaces(K3sNamespacesInput),
    K3sKubeconfig(K3sKubeconfigInput),
    K3sInstall(K3sInstallInput),
    HelmInstallCli(HelmInstallCliInput),
    HelmTemplate(HelmTemplateInput),
    RemoveFixture(String),
    McpVerifierSecret(Verifiers),
    BaseImagePlan(PathBuf),
    BaseImageBuild(base_image::BuildInput),
    BaseImageImport(base_image::BuildInput),
    WorkloadLogs {
        namespace: String,
        release: String,
        container: String,
        target: crate::port::WorkloadLogTarget,
        tail_lines: u32,
    },
    AgentSmokeCheck(agent_smoke::Agent),
    LoadBalancerPlan(load_balancer::PlanInput),
    TunnelPlan(TunnelInput),
    TunnelApply(TunnelInput),
    PostgresPlan,
    PostgresInstall,
    PostgresRender(PathBuf),
    PostgresSql(PathBuf),
    StopHostPostgresClients,
    MigrateHostPostgres,
    PostgresManagerCredentials,
    RuntimeReleaseStage(crate::runtime_release::StageInput),
    RuntimeReleasePromote(crate::runtime_release::promotion::Promotion),
    RuntimeReleaseVerifyCi(crate::runtime_release::ci_smoke::VerifyInput),
    CleanPostgresManagerDraft(String),
    TcpForward(PathBuf, crate::tcp_forward::Action),
    FenceHostPostgresSource,
    PostgresSchema(PathBuf, SchemaAction),
    HelmUpgradeInstall(HelmUpgradeInstallInput),
    HelmUninstall(HelmUninstallInput),
    HelmStatus(HelmStatusInput),
    HelmContractCheck(HelmContractCheckInput),
    K3sServiceHealth(HelmServiceHealthInput),
    K3sLiveSmoke(LiveK3sSmokeInput),
    MacNodeValidateConfig(PathBuf),
}

impl Payload for K8sPayload {
    type Kind = K8sKind;

    fn kind(&self) -> Self::Kind {
        match self {
            Self::ConfigureJetStream(_) => K8sKind::ConfigureJetStream,
            Self::OrchestratorDlqList(_) => K8sKind::OrchestratorDlqList,
            Self::ControlHostService { .. } => K8sKind::ControlHostService,
            Self::K3sStatus => K8sKind::K3sStatus,
            Self::K3sResources => K8sKind::K3sResources,
            Self::K3sNamespaces(_) => K8sKind::K3sNamespaces,
            Self::K3sKubeconfig(_) => K8sKind::K3sKubeconfig,
            Self::K3sInstall(_) => K8sKind::K3sInstall,
            Self::HelmInstallCli(_) => K8sKind::HelmInstallCli,
            Self::HelmTemplate(_) => K8sKind::HelmTemplate,
            Self::RemoveFixture(_) => K8sKind::RemoveFixture,
            Self::McpVerifierSecret(_) => K8sKind::McpVerifierSecret,
            Self::BaseImagePlan(_) => K8sKind::BaseImagePlan,
            Self::BaseImageBuild(_) => K8sKind::BaseImageBuild,
            Self::BaseImageImport(_) => K8sKind::BaseImageImport,
            Self::WorkloadLogs { .. } => K8sKind::WorkloadLogs,
            Self::AgentSmokeCheck(_) => K8sKind::AgentSmokeCheck,
            Self::LoadBalancerPlan(_) => K8sKind::LoadBalancerPlan,
            Self::TunnelPlan(_) => K8sKind::TunnelPlan,
            Self::TunnelApply(_) => K8sKind::TunnelApply,
            Self::PostgresPlan => K8sKind::PostgresPlan,
            Self::PostgresInstall => K8sKind::PostgresInstall,
            Self::PostgresRender(_) => K8sKind::PostgresRender,
            Self::PostgresSql(_) => K8sKind::PostgresSql,
            Self::FenceHostPostgresSource => K8sKind::FenceHostPostgresSource,
            Self::RuntimeReleaseStage(_) => K8sKind::RuntimeReleaseStage,
            Self::RuntimeReleasePromote(_) => K8sKind::RuntimeReleasePromote,
            Self::RuntimeReleaseVerifyCi(_) => K8sKind::RuntimeReleaseVerifyCi,
            Self::CleanPostgresManagerDraft(_) => K8sKind::CleanPostgresManagerDraft,
            Self::PostgresManagerCredentials => K8sKind::PostgresManagerCredentials,
            Self::TcpForward(_, crate::tcp_forward::Action::Plan) => K8sKind::TcpForwardPlan,
            Self::TcpForward(_, crate::tcp_forward::Action::Apply) => K8sKind::TcpForwardApply,
            Self::MigrateHostPostgres => K8sKind::MigrateHostPostgres,
            Self::StopHostPostgresClients => K8sKind::StopHostPostgresClients,
            Self::PostgresSchema(_, SchemaAction::Apply { .. }) => K8sKind::PostgresSchemaApply,
            Self::PostgresSchema(_, _) => K8sKind::PostgresSchemaPreview,
            Self::HelmUpgradeInstall(_) => K8sKind::HelmUpgradeInstall,
            Self::HelmUninstall(_) => K8sKind::HelmUninstall,
            Self::HelmStatus(_) => K8sKind::HelmStatus,
            Self::HelmContractCheck(_) => K8sKind::HelmContractCheck,
            Self::K3sServiceHealth(_) => K8sKind::K3sServiceHealth,
            Self::K3sLiveSmoke(_) => K8sKind::K3sLiveSmoke,
            Self::MacNodeValidateConfig(_) => K8sKind::MacNodeValidateConfig,
        }
    }
}

/// Unified typed response returned from a dispatched `forge-k8s` route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum K8sResponse {
    JetStreamConfigured(crate::jetstream::Report),
    OrchestratorDeadLetters(Vec<crate::runtime_release::orchestrator::ListedDeadLetter>),
    HostServiceControlled {
        enabled: bool,
    },
    K3sStatus(K3sStatusReport),
    K3sResources(K3sResourcesReport),
    K3sNamespaces(K3sNamespacesReport),
    K3sKubeconfig(K3sKubeconfigReport),
    K3sInstall(K3sInstallReport),
    HelmInstallCli(HelmInstallCliReport),
    HelmTemplate(HelmTemplateReport),
    RemoveFixture,
    McpVerifierSecret,
    BaseImage(base_image::Report),
    BaseImageImported,
    WorkloadLogs(String),
    AgentSmokeCheck(agent_smoke::Report),
    LoadBalancerPlan(load_balancer::Report),
    Tunnel(TunnelReport),
    Postgres(PostgresReport),
    PostgresRender(PostgresRenderReport),
    PostgresSql(PostgresSqlReport),
    HostPostgresClientsStopped,
    HostPostgresMigrated(PathBuf),
    TcpForward(crate::tcp_forward::Report),
    PostgresManagerCredentials(PostgresManagerCredentials),
    RuntimeRelease(crate::runtime_release::Report),
    RuntimeReleasePromotion(crate::runtime_release::promotion::PromotionReport),
    RuntimeCiSmoke(crate::runtime_release::ci_smoke::VerifiedSmoke),
    PostgresManagerDraftCleaned,
    HostPostgresSourceFenced,
    PostgresSchema(SchemaReport),
    HelmUpgradeInstall(HelmUpgradeInstallReport),
    HelmUninstall(HelmUninstallReport),
    HelmStatus(HelmReleaseStatus),
    HelmContractCheck(HelmContractReport),
    K3sServiceHealth(HelmServiceHealthReport),
    K3sLiveSmoke(LiveK3sSmokeReport),
    MacNodeConfigValidated {
        node_name: String,
        egress_namespace: String,
        outbox_dir: PathBuf,
        repos: Vec<String>,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostgresManagerCredentials {
    pub(super) database_password: String,
    pub(super) certificate: String,
}

impl fmt::Debug for PostgresManagerCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PostgresManagerCredentials([redacted])")
    }
}

/// Host-verified authorization context checked independently by [`K8sAdmissionPolicy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K8sCallerContext {
    pub authenticated: bool,
    pub target_namespace: Option<String>,
    pub allow_mutation: bool,
    pub allow_dry_run_only: bool,
    pub allow_ephemeral_smoke_namespace: bool,
}

impl K8sCallerContext {
    pub fn read_only() -> Self {
        Self {
            authenticated: true,
            target_namespace: None,
            allow_mutation: false,
            allow_dry_run_only: true,
            allow_ephemeral_smoke_namespace: false,
        }
    }

    pub fn mutating_namespace(namespace: impl Into<String>) -> Self {
        Self {
            authenticated: true,
            target_namespace: Some(namespace.into()),
            allow_mutation: true,
            allow_dry_run_only: false,
            allow_ephemeral_smoke_namespace: false,
        }
    }
}

/// Bound collaborators injected into the header-routed `forge-k8s` [`Bridge`].
#[derive(Clone)]
pub struct K8sBridgeState<K, H, P> {
    pub config: K8sConfig,
    pub k3s: K,
    pub helm: H,
    pub http: P,
    pub fs: Arc<dyn FsOps>,
    pub sleeper: Arc<dyn Sleeper>,
}

impl<K, H, P> K8sBridgeState<K, H, P> {
    pub fn new(config: K8sConfig, k3s: K, helm: H, http: P, fs: Arc<dyn FsOps>) -> Self {
        Self {
            config,
            k3s,
            helm,
            http,
            fs,
            sleeper: Arc::new(StdSleeper),
        }
    }
}

/// Combined dispatch context carrying both verified caller policy metadata and collaborators.
#[derive(Clone)]
pub struct K8sBridgeContext<K, H, P> {
    pub caller: K8sCallerContext,
    pub state: K8sBridgeState<K, H, P>,
}

/// Error returned while registering routes onto the `forge-k8s` [`Bridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeBuildError {
    Header(HeaderError),
    Duplicate(DuplicateRoute),
}

impl fmt::Display for BridgeBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(e) => write!(f, "invalid k8s route header: {e}"),
            Self::Duplicate(e) => write!(f, "duplicate k8s route: {e}"),
        }
    }
}

impl Error for BridgeBuildError {}

impl From<HeaderError> for BridgeBuildError {
    fn from(value: HeaderError) -> Self {
        Self::Header(value)
    }
}

impl From<DuplicateRoute> for BridgeBuildError {
    fn from(value: DuplicateRoute) -> Self {
        Self::Duplicate(value)
    }
}
