//! Header-routed `Bridge`, typed `Payload`, and namespace/mutation `AdmissionPolicy`.

use crate::base_image;
use crate::config::K8sConfig;
use crate::error::K8sError;
use crate::helm::parse::HelmReleaseStatus;
use crate::helm::postgres::{PostgresAction, PostgresReport, PostgresTask, POSTGRES_NAMESPACE};
use crate::helm::tasks::{
    HelmStatusInput, HelmStatusTask, HelmTemplateInput, HelmTemplateReport, HelmTemplateTask,
    HelmUninstallInput, HelmUninstallReport, HelmUninstallTask, HelmUpgradeInstallInput,
    HelmUpgradeInstallReport, HelmUpgradeInstallTask,
};
use crate::k3s::postgres_sql::{
    PostgresRenderReport, PostgresRenderTask, PostgresSqlReport, PostgresSqlTask,
};
use crate::k3s::schema_pipeline::{SchemaAction, SchemaReport, SchemaTask};
use crate::k3s::tasks::{
    HelmInstallCliInput, HelmInstallCliReport, HelmInstallCliTask, K3sInstallInput,
    K3sInstallReport, K3sInstallTask, K3sKubeconfigInput, K3sKubeconfigReport, K3sKubeconfigTask,
    K3sNamespacesInput, K3sNamespacesReport, K3sNamespacesTask, K3sResourcesReport,
    K3sResourcesTask, K3sStatusReport, K3sStatusTask, BASELINE_NAMESPACES,
};
use crate::load_balancer;
use crate::mcp_release::{self, TunnelInput, TunnelReport, Verifiers};
use crate::port::{
    HelmRequest, HelmResponse, HttpProbeRequest, HttpProbeResponse, K3sRequest, Sleeper, StdSleeper,
};
use crate::verify::contract::{HelmContractCheckInput, HelmContractCheckTask, HelmContractReport};
use crate::verify::health::{
    HelmServiceHealthInput, HelmServiceHealthReport, HelmServiceHealthTask,
};
use crate::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeReport, LiveK3sSmokeTask};
use forge_clients::fs::FsOps;
use forge_core::bridge::{Bridge, DuplicateRoute, RegistryBuilder};
use forge_core::ingress::{
    AdmissionDenied, AdmissionPolicy, Header, HeaderError, Payload, RouteKey,
};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub const CONTRACT_VERSION: u16 = 1;
pub const EPHEMERAL_SMOKE_PREFIX: &str = "forge-hello-smoke-";

pub const ROUTE_K3S_STATUS: &str = "k3s.status";
pub const ROUTE_K3S_RESOURCES: &str = "k3s.resources";
pub const ROUTE_K3S_NAMESPACES: &str = "k3s.namespaces";
pub const ROUTE_K3S_KUBECONFIG: &str = "k3s.kubeconfig";
pub const ROUTE_K3S_INSTALL: &str = "k3s.install";
pub const ROUTE_HELM_INSTALL_CLI: &str = "helm.install_cli";
pub const ROUTE_POSTGRES_PLAN: &str = "helm.postgres_plan";
pub const ROUTE_POSTGRES_INSTALL: &str = "helm.postgres_install";
pub const ROUTE_POSTGRES_RENDER: &str = "k3s.postgres_render";
pub const ROUTE_POSTGRES_SCHEMA_PREVIEW: &str = "k3s.postgres_schema_preview";
pub const ROUTE_POSTGRES_SCHEMA_APPLY: &str = "k3s.postgres_schema_apply";
pub const ROUTE_RUNTIME_RELEASE_STAGE: &str = "runtime.release_stage";
pub const ROUTE_POSTGRES_MANAGER_CLEAN: &str = "postgres.manager_clean_draft";
pub const ROUTE_POSTGRES_MANAGER_CREDENTIALS: &str = "postgres.manager_credentials";
pub const ROUTE_TCP_FORWARD_PLAN: &str = "postgres.tcp_forward_plan";
pub const ROUTE_TCP_FORWARD_APPLY: &str = "postgres.tcp_forward_apply";
pub const ROUTE_POSTGRES_HOST_FENCE: &str = "postgres.host_fence";
pub const ROUTE_POSTGRES_HOST_MIGRATE: &str = "postgres.host_migrate";
pub const ROUTE_POSTGRES_HOST_CLIENTS_STOP: &str = "postgres.host_clients_stop";
pub const ROUTE_POSTGRES_SQL: &str = "k3s.postgres_sql";
pub const ROUTE_REMOVE_FIXTURE: &str = "k3s.remove_fixture";
pub const ROUTE_MCP_VERIFY_SECRET: &str = "k3s.mcp_verifier_secret";
pub const ROUTE_BASE_IMAGE_PLAN: &str = "k3s.base_image_plan";
pub const ROUTE_BASE_IMAGE_BUILD: &str = "k3s.base_image_build";
pub const ROUTE_BASE_IMAGE_IMPORT: &str = "k3s.base_image_import";
pub const ROUTE_WORKLOAD_LOGS: &str = "k3s.workload_logs";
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

/// Finite variant tag verified against the registered [`RouteKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K8sKind {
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
}

/// Typed dispatch payload routed across the `forge-k8s` [`Bridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum K8sPayload {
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
    },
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
    RuntimeReleaseStage(crate::runtime_release::Input),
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
}

impl Payload for K8sPayload {
    type Kind = K8sKind;

    fn kind(&self) -> Self::Kind {
        match self {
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
            Self::LoadBalancerPlan(_) => K8sKind::LoadBalancerPlan,
            Self::TunnelPlan(_) => K8sKind::TunnelPlan,
            Self::TunnelApply(_) => K8sKind::TunnelApply,
            Self::PostgresPlan => K8sKind::PostgresPlan,
            Self::PostgresInstall => K8sKind::PostgresInstall,
            Self::PostgresRender(_) => K8sKind::PostgresRender,
            Self::PostgresSql(_) => K8sKind::PostgresSql,
            Self::FenceHostPostgresSource => K8sKind::FenceHostPostgresSource,
            Self::RuntimeReleaseStage(_) => K8sKind::RuntimeReleaseStage,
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
        }
    }
}

/// Unified typed response returned from a dispatched `forge-k8s` route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum K8sResponse {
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
    PostgresManagerDraftCleaned,
    HostPostgresSourceFenced,
    PostgresSchema(SchemaReport),
    HelmUpgradeInstall(HelmUpgradeInstallReport),
    HelmUninstall(HelmUninstallReport),
    HelmStatus(HelmReleaseStatus),
    HelmContractCheck(HelmContractReport),
    K3sServiceHealth(HelmServiceHealthReport),
    K3sLiveSmoke(LiveK3sSmokeReport),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostgresManagerCredentials {
    database_password: String,
    certificate: String,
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

/// Admission policy enforcing authentication, namespace allowlist, and mutation authority
/// before any [`IoClient::execute`] call occurs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K8sAdmissionPolicy {
    pub allowed_namespaces: Vec<String>,
}

impl K8sAdmissionPolicy {
    pub fn from_config(config: &K8sConfig) -> Self {
        Self {
            allowed_namespaces: config.helm.allowed_namespaces.clone(),
        }
    }

    fn namespace_permitted(&self, ns: &str, context: &K8sCallerContext, route: &str) -> bool {
        if route == ROUTE_K3S_LIVE_SMOKE
            && context.allow_ephemeral_smoke_namespace
            && ns.starts_with(EPHEMERAL_SMOKE_PREFIX)
        {
            return true;
        }
        self.allowed_namespaces.iter().any(|allowed| allowed == ns)
    }
}

impl<K, H, P> AdmissionPolicy<K8sBridgeContext<K, H, P>> for K8sAdmissionPolicy {
    fn admit(
        &self,
        header: &Header,
        context: &K8sBridgeContext<K, H, P>,
    ) -> Result<(), AdmissionDenied> {
        let caller = &context.caller;
        if !caller.authenticated {
            return Err(AdmissionDenied);
        }
        let dest = header.route().destination();
        if matches!(
            dest,
            ROUTE_POSTGRES_HOST_CLIENTS_STOP
                | ROUTE_POSTGRES_HOST_MIGRATE
                | ROUTE_POSTGRES_HOST_FENCE
                | ROUTE_TCP_FORWARD_APPLY
                | ROUTE_RUNTIME_RELEASE_STAGE
        ) {
            return if caller.allow_mutation && caller.target_namespace.is_none() {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == ROUTE_POSTGRES_MANAGER_CREDENTIALS
            && (caller.target_namespace.as_deref() != Some(POSTGRES_NAMESPACE)
                || !context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == POSTGRES_NAMESPACE))
        {
            return Err(AdmissionDenied);
        }
        if matches!(
            dest,
            ROUTE_POSTGRES_SQL | ROUTE_POSTGRES_SCHEMA_APPLY | ROUTE_POSTGRES_MANAGER_CLEAN
        ) {
            return if caller.allow_mutation
                && caller.target_namespace.as_deref() == Some(POSTGRES_NAMESPACE)
                && context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == POSTGRES_NAMESPACE)
            {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == ROUTE_POSTGRES_INSTALL
            && caller.target_namespace.as_deref() != Some(POSTGRES_NAMESPACE)
        {
            return Err(AdmissionDenied);
        }
        if dest == ROUTE_POSTGRES_PLAN
            && caller
                .target_namespace
                .as_deref()
                .is_some_and(|ns| ns != POSTGRES_NAMESPACE)
        {
            return Err(AdmissionDenied);
        }
        let is_mutating = matches!(
            dest,
            ROUTE_K3S_NAMESPACES
                | ROUTE_K3S_INSTALL
                | ROUTE_BASE_IMAGE_BUILD
                | ROUTE_BASE_IMAGE_IMPORT
                | ROUTE_REMOVE_FIXTURE
                | ROUTE_MCP_VERIFY_SECRET
                | ROUTE_TUNNEL_APPLY
                | ROUTE_HELM_INSTALL_CLI
                | ROUTE_POSTGRES_INSTALL
                | ROUTE_HELM_UPGRADE_INSTALL
                | ROUTE_HELM_UNINSTALL
                | ROUTE_K3S_LIVE_SMOKE
        );
        if is_mutating
            && !caller.allow_mutation
            && !(dest == ROUTE_HELM_UPGRADE_INSTALL && caller.allow_dry_run_only)
        {
            return Err(AdmissionDenied);
        }
        if let Some(ns) = &caller.target_namespace {
            if !self.namespace_permitted(ns, caller, dest) {
                return Err(AdmissionDenied);
            }
        }
        Ok(())
    }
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

fn check_allowed_namespace(allowed: &[String], ns: &str) -> Result<(), K8sError> {
    if allowed.iter().any(|a| a == ns) {
        Ok(())
    } else {
        Err(K8sError::Admission(format!(
            "namespace `{ns}` is outside configured allowed_namespaces"
        )))
    }
}

pub type K8sBridge<'a, K, H, P> =
    Bridge<'a, K8sPayload, K8sBridgeContext<K, H, P>, K8sResponse, K8sError, K8sAdmissionPolicy>;

/// Construct and freeze the header-routed `forge-k8s` [`Bridge`].
pub fn build_bridge<'a, K, H, P>(
    config: &K8sConfig,
) -> Result<K8sBridge<'a, K, H, P>, BridgeBuildError>
where
    K: IoClient<Request = K3sRequest, Response = crate::port::K3sResponse, Error = K8sError>
        + Clone
        + 'a,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError> + Clone + 'a,
    P: IoClient<Request = HttpProbeRequest, Response = HttpProbeResponse, Error = K8sError>
        + Clone
        + 'a,
{
    let mut builder: RegistryBuilder<
        'a,
        K8sPayload,
        K8sBridgeContext<K, H, P>,
        K8sResponse,
        K8sError,
    > = RegistryBuilder::new();

    builder.register(
        RouteKey::new(ROUTE_REMOVE_FIXTURE, CONTRACT_VERSION)?,
        K8sKind::RemoveFixture,
        |payload, ctx| {
            let K8sPayload::RemoveFixture(namespace) = payload else {
                unreachable!()
            };
            check_allowed_namespace(&ctx.state.config.k3s.allowed_namespaces, &namespace)?;
            if !namespace.starts_with("forge-")
                || !namespace.ends_with("-fixture")
                || ctx.caller.target_namespace.as_deref() != Some(namespace.as_str())
            {
                return Err(K8sError::Admission(
                    "expected an explicitly allowed Forge fixture namespace".into(),
                ));
            }
            let result = ctx.state.k3s.execute(K3sRequest::KubectlDeleteNamespace {
                namespace,
                wait: true,
                timeout_secs: 60,
            })?;
            if result.exit_code != 0 {
                return Err(K8sError::CleanupFailed(result.stderr));
            }
            Ok(K8sResponse::RemoveFixture)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_MCP_VERIFY_SECRET, CONTRACT_VERSION)?,
        K8sKind::McpVerifierSecret,
        |payload, ctx| {
            let K8sPayload::McpVerifierSecret(input) = payload else {
                unreachable!()
            };
            check_allowed_namespace(&ctx.state.config.k3s.allowed_namespaces, &input.namespace)?;
            if ctx.caller.target_namespace.as_deref() != Some(input.namespace.as_str()) {
                return Err(K8sError::Admission(
                    "verifier Secret namespace mismatch".into(),
                ));
            }
            mcp_release::publish_verifiers(ctx.state.fs.as_ref(), &ctx.state.k3s, input)?;
            Ok(K8sResponse::McpVerifierSecret)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_BASE_IMAGE_PLAN, CONTRACT_VERSION)?,
        K8sKind::BaseImagePlan,
        |payload, ctx| {
            let K8sPayload::BaseImagePlan(file) = payload else {
                unreachable!()
            };
            base_image::plan(ctx.state.fs.as_ref(), &file).map(K8sResponse::BaseImage)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_BASE_IMAGE_BUILD, CONTRACT_VERSION)?,
        K8sKind::BaseImageBuild,
        |payload, ctx| {
            let K8sPayload::BaseImageBuild(input) = payload else {
                unreachable!()
            };
            base_image::build(ctx.state.fs.as_ref(), &ctx.state.k3s, input)
                .map(K8sResponse::BaseImage)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_BASE_IMAGE_IMPORT, CONTRACT_VERSION)?,
        K8sKind::BaseImageImport,
        |payload, ctx| {
            let K8sPayload::BaseImageImport(input) = payload else {
                unreachable!()
            };
            base_image::import(ctx.state.fs.as_ref(), &ctx.state.k3s, input)?;
            Ok(K8sResponse::BaseImageImported)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_WORKLOAD_LOGS, CONTRACT_VERSION)?,
        K8sKind::WorkloadLogs,
        |payload, ctx| {
            let K8sPayload::WorkloadLogs {
                namespace,
                release,
                container,
            } = payload
            else {
                unreachable!()
            };
            check_allowed_namespace(&ctx.state.config.k3s.allowed_namespaces, &namespace)?;
            let response = ctx.state.k3s.execute(K3sRequest::WorkloadLogs {
                namespace,
                release,
                container,
            })?;
            if response.exit_code != 0 {
                return Err(K8sError::CommandFailed {
                    command: "inspect workload logs".into(),
                    exit_code: response.exit_code,
                    stderr: response.stderr,
                });
            }
            Ok(K8sResponse::WorkloadLogs(response.stdout_str()))
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_LOAD_BALANCER_PLAN, CONTRACT_VERSION)?,
        K8sKind::LoadBalancerPlan,
        |payload, ctx| {
            let K8sPayload::LoadBalancerPlan(input) = payload else {
                unreachable!()
            };
            load_balancer::plan(
                ctx.state.fs.as_ref(),
                &ctx.state.k3s,
                input,
                &ctx.state.config.k3s.allowed_namespaces,
            )
            .map(K8sResponse::LoadBalancerPlan)
        },
    )?;
    for (route, kind) in [
        (ROUTE_TUNNEL_PLAN, K8sKind::TunnelPlan),
        (ROUTE_TUNNEL_APPLY, K8sKind::TunnelApply),
    ] {
        builder.register(
            RouteKey::new(route, CONTRACT_VERSION)?,
            kind,
            move |payload, ctx| {
                let input = match payload {
                    K8sPayload::TunnelPlan(mut input) => {
                        input.apply = false;
                        input
                    }
                    K8sPayload::TunnelApply(mut input) => {
                        input.apply = true;
                        input
                    }
                    _ => unreachable!(),
                };
                mcp_release::tunnel_origin(
                    ctx.state.fs.as_ref(),
                    &ctx.state.k3s,
                    input,
                    &ctx.state.config.k3s.allowed_namespaces,
                )
                .map(K8sResponse::Tunnel)
            },
        )?;
    }

    builder.register(
        RouteKey::new(ROUTE_K3S_STATUS, CONTRACT_VERSION)?,
        K8sKind::K3sStatus,
        |payload, ctx| match payload {
            K8sPayload::K3sStatus => K3sStatusTask::new(ctx.state.k3s.clone())
                .run(())
                .map(K8sResponse::K3sStatus),
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_RESOURCES, CONTRACT_VERSION)?,
        K8sKind::K3sResources,
        |payload, ctx| match payload {
            K8sPayload::K3sResources => K3sResourcesTask::new(ctx.state.k3s.clone())
                .run(())
                .map(K8sResponse::K3sResources),
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_NAMESPACES, CONTRACT_VERSION)?,
        K8sKind::K3sNamespaces,
        |payload, ctx| match payload {
            K8sPayload::K3sNamespaces(input) => {
                let check_list: Vec<&str> = if input.namespaces.is_empty() {
                    BASELINE_NAMESPACES.to_vec()
                } else {
                    input.namespaces.iter().map(String::as_str).collect()
                };
                for ns in check_list {
                    check_allowed_namespace(&ctx.state.config.k3s.allowed_namespaces, ns)?;
                }
                K3sNamespacesTask::new(ctx.state.k3s.clone())
                    .run(input)
                    .map(K8sResponse::K3sNamespaces)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_KUBECONFIG, CONTRACT_VERSION)?,
        K8sKind::K3sKubeconfig,
        |payload, ctx| match payload {
            K8sPayload::K3sKubeconfig(input) => {
                K3sKubeconfigTask::new(ctx.state.k3s.clone(), Arc::clone(&ctx.state.fs))
                    .run(input)
                    .map(K8sResponse::K3sKubeconfig)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_RUNTIME_RELEASE_STAGE, CONTRACT_VERSION)?,
        K8sKind::RuntimeReleaseStage,
        |payload, ctx| {
            let K8sPayload::RuntimeReleaseStage(input) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            crate::runtime_release::stage(ctx.state.fs.as_ref(), &ctx.state.k3s, input)
                .map(K8sResponse::RuntimeRelease)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_MANAGER_CLEAN, CONTRACT_VERSION)?,
        K8sKind::CleanPostgresManagerDraft,
        |payload, ctx| {
            let K8sPayload::CleanPostgresManagerDraft(uid) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            crate::manager_draft::cleanup(&ctx.state.k3s, &uid)?;
            Ok(K8sResponse::PostgresManagerDraftCleaned)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_MANAGER_CREDENTIALS, CONTRACT_VERSION)?,
        K8sKind::PostgresManagerCredentials,
        |_payload, ctx| {
            let response = ctx
                .state
                .k3s
                .execute(K3sRequest::ReadPostgresManagerCredentials)?;
            if response.exit_code != 0 {
                return Err(K8sError::NotReady(
                    "PostgreSQL manager credentials are unavailable".into(),
                ));
            }
            let credentials: PostgresManagerCredentials = serde_json::from_slice(&response.stdout)
                .map_err(|_| {
                    K8sError::Validation("invalid PostgreSQL manager credential response".into())
                })?;
            if credentials.database_password.is_empty()
                || !credentials
                    .certificate
                    .starts_with("-----BEGIN CERTIFICATE-----")
            {
                return Err(K8sError::Validation(
                    "incomplete PostgreSQL manager credentials".into(),
                ));
            }
            Ok(K8sResponse::PostgresManagerCredentials(credentials))
        },
    )?;
    for (route, kind) in [
        (ROUTE_TCP_FORWARD_PLAN, K8sKind::TcpForwardPlan),
        (ROUTE_TCP_FORWARD_APPLY, K8sKind::TcpForwardApply),
    ] {
        builder.register(
            RouteKey::new(route, CONTRACT_VERSION)?,
            kind,
            |payload, ctx| {
                let K8sPayload::TcpForward(file, action) = payload else {
                    unreachable!("bridge guarantees variant match");
                };
                crate::tcp_forward::run(ctx.state.fs.as_ref(), &ctx.state.k3s, &file, action)
                    .map(K8sResponse::TcpForward)
            },
        )?;
    }
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_HOST_FENCE, CONTRACT_VERSION)?,
        K8sKind::FenceHostPostgresSource,
        |_payload, ctx| {
            crate::postgres_host_migration::fence_source(&ctx.state.k3s)?;
            Ok(K8sResponse::HostPostgresSourceFenced)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_HOST_MIGRATE, CONTRACT_VERSION)?,
        K8sKind::MigrateHostPostgres,
        |_payload, ctx| {
            crate::postgres_host_migration::migrate(ctx.state.fs.as_ref(), &ctx.state.k3s)
                .map(K8sResponse::HostPostgresMigrated)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_HOST_CLIENTS_STOP, CONTRACT_VERSION)?,
        K8sKind::StopHostPostgresClients,
        |_payload, ctx| {
            let hostname = ctx.state.k3s.execute(K3sRequest::Hostname)?;
            if hostname.exit_code != 0 || hostname.stdout_str().trim() != "mission-control" {
                return Err(K8sError::Validation(
                    "this operation requires the Mission Control host".into(),
                ));
            }
            let result = ctx.state.k3s.execute(K3sRequest::StopHostPostgresClients)?;
            if result.exit_code != 0 {
                return Err(K8sError::CommandFailed {
                    command: "stop Mission Control PostgreSQL client services".into(),
                    exit_code: result.exit_code,
                    stderr: result.stderr,
                });
            }
            Ok(K8sResponse::HostPostgresClientsStopped)
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_INSTALL, CONTRACT_VERSION)?,
        K8sKind::K3sInstall,
        |payload, ctx| match payload {
            K8sPayload::K3sInstall(input) => K3sInstallTask::with_sleeper(
                ctx.state.config.k3s.clone(),
                ctx.state.k3s.clone(),
                Arc::clone(&ctx.state.fs),
                Arc::clone(&ctx.state.sleeper),
            )
            .run(input)
            .map(K8sResponse::K3sInstall),
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_HELM_INSTALL_CLI, CONTRACT_VERSION)?,
        K8sKind::HelmInstallCli,
        |payload, ctx| match payload {
            K8sPayload::HelmInstallCli(input) => {
                HelmInstallCliTask::new(ctx.state.k3s.clone(), ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmInstallCli)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_RENDER, CONTRACT_VERSION)?,
        K8sKind::PostgresRender,
        |payload, ctx| match payload {
            K8sPayload::PostgresRender(path) => PostgresRenderTask(Arc::clone(&ctx.state.fs))
                .run(path)
                .map(K8sResponse::PostgresRender),
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_POSTGRES_SQL, CONTRACT_VERSION)?,
        K8sKind::PostgresSql,
        |payload, ctx| match payload {
            K8sPayload::PostgresSql(path) => {
                PostgresSqlTask::new(ctx.state.k3s.clone(), Arc::clone(&ctx.state.fs))
                    .run(path)
                    .map(K8sResponse::PostgresSql)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    for (route, kind) in [
        (
            ROUTE_POSTGRES_SCHEMA_PREVIEW,
            K8sKind::PostgresSchemaPreview,
        ),
        (ROUTE_POSTGRES_SCHEMA_APPLY, K8sKind::PostgresSchemaApply),
    ] {
        builder.register(
            RouteKey::new(route, CONTRACT_VERSION)?,
            kind,
            |payload, ctx| match payload {
                K8sPayload::PostgresSchema(path, action) => {
                    SchemaTask::new(ctx.state.k3s.clone(), Arc::clone(&ctx.state.fs))
                        .run((path, action))
                        .map(K8sResponse::PostgresSchema)
                }
                _ => unreachable!("bridge guarantees variant match"),
            },
        )?;
    }
    for (route, kind, action) in [
        (
            ROUTE_POSTGRES_PLAN,
            K8sKind::PostgresPlan,
            PostgresAction::Plan,
        ),
        (
            ROUTE_POSTGRES_INSTALL,
            K8sKind::PostgresInstall,
            PostgresAction::Install,
        ),
    ] {
        builder.register(
            RouteKey::new(route, CONTRACT_VERSION)?,
            kind,
            move |_, ctx| {
                PostgresTask::new(
                    ctx.state.config.helm.clone(),
                    ctx.state.helm.clone(),
                    Arc::clone(&ctx.state.fs),
                )
                .run(action.clone())
                .map(K8sResponse::Postgres)
            },
        )?;
    }
    builder.register(
        RouteKey::new(ROUTE_HELM_TEMPLATE, CONTRACT_VERSION)?,
        K8sKind::HelmTemplate,
        |payload, ctx| match payload {
            K8sPayload::HelmTemplate(input) => {
                check_allowed_namespace(
                    &ctx.state.config.helm.allowed_namespaces,
                    &input.namespace,
                )?;
                HelmTemplateTask::new(ctx.state.config.helm.clone(), ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmTemplate)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_HELM_UPGRADE_INSTALL, CONTRACT_VERSION)?,
        K8sKind::HelmUpgradeInstall,
        |payload, ctx| match payload {
            K8sPayload::HelmUpgradeInstall(input) => {
                check_allowed_namespace(
                    &ctx.state.config.helm.allowed_namespaces,
                    &input.namespace,
                )?;
                if !input.dry_run && !ctx.caller.allow_mutation {
                    return Err(K8sError::Admission(
                        "mutating helm.upgrade_install requires allow_mutation = true".into(),
                    ));
                }
                HelmUpgradeInstallTask::new(ctx.state.config.helm.clone(), ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmUpgradeInstall)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_HELM_UNINSTALL, CONTRACT_VERSION)?,
        K8sKind::HelmUninstall,
        |payload, ctx| match payload {
            K8sPayload::HelmUninstall(input) => {
                check_allowed_namespace(
                    &ctx.state.config.helm.allowed_namespaces,
                    &input.namespace,
                )?;
                HelmUninstallTask::new(ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmUninstall)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_HELM_STATUS, CONTRACT_VERSION)?,
        K8sKind::HelmStatus,
        |payload, ctx| match payload {
            K8sPayload::HelmStatus(input) => {
                check_allowed_namespace(
                    &ctx.state.config.helm.allowed_namespaces,
                    &input.namespace,
                )?;
                HelmStatusTask::new(ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmStatus)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_HELM_CONTRACT_CHECK, CONTRACT_VERSION)?,
        K8sKind::HelmContractCheck,
        |payload, ctx| match payload {
            K8sPayload::HelmContractCheck(input) => {
                HelmContractCheckTask::new(ctx.state.config.helm.clone(), ctx.state.helm.clone())
                    .run(input)
                    .map(K8sResponse::HelmContractCheck)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_SERVICE_HEALTH, CONTRACT_VERSION)?,
        K8sKind::K3sServiceHealth,
        |payload, ctx| match payload {
            K8sPayload::K3sServiceHealth(input) => {
                HelmServiceHealthTask::new(ctx.state.helm.clone(), ctx.state.k3s.clone())
                    .run(input)
                    .map(K8sResponse::K3sServiceHealth)
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_K3S_LIVE_SMOKE, CONTRACT_VERSION)?,
        K8sKind::K3sLiveSmoke,
        |payload, ctx| match payload {
            K8sPayload::K3sLiveSmoke(input) => LiveK3sSmokeTask::new(
                ctx.state.config.helm.clone(),
                ctx.state.k3s.clone(),
                ctx.state.helm.clone(),
                ctx.state.http.clone(),
                Arc::clone(&ctx.state.fs),
            )
            .run(input)
            .map(K8sResponse::K3sLiveSmoke),
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;

    Ok(Bridge::new(
        builder.freeze(),
        K8sAdmissionPolicy::from_config(config),
    ))
}
