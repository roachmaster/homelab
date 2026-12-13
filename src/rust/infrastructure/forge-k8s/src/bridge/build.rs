//! Register routes and freeze the header-routed `forge-k8s` bridge.

use std::sync::Arc;

use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::ingress::RouteKey;
use forge_core::io_client::IoClient;
use forge_core::task::Task;

use super::admission::K8sAdmissionPolicy;
use super::contract::*;
use super::runtime;
use crate::agent_smoke;
use crate::base_image;
use crate::config::K8sConfig;
use crate::error::K8sError;
use crate::helm::postgres::{PostgresAction, PostgresTask};
use crate::helm::tasks::{
    HelmStatusTask, HelmTemplateTask, HelmUninstallTask, HelmUpgradeInstallTask,
};
use crate::k3s::postgres_sql::{PostgresRenderTask, PostgresSqlTask};
use crate::k3s::schema_pipeline::SchemaTask;
use crate::k3s::tasks::{
    HelmInstallCliTask, K3sInstallTask, K3sKubeconfigTask, K3sNamespacesTask, K3sResourcesTask,
    K3sStatusTask, BASELINE_NAMESPACES,
};
use crate::load_balancer;
use crate::mac_node::MacValidateConfigTask;
use crate::mcp_release;
use crate::port::{HelmRequest, HelmResponse, HttpProbeRequest, HttpProbeResponse, K3sRequest};
use crate::verify::contract::HelmContractCheckTask;
use crate::verify::health::HelmServiceHealthTask;
use crate::verify::smoke::LiveK3sSmokeTask;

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
        RouteKey::new(ROUTE_JETSTREAM_CONFIGURE, CONTRACT_VERSION)?,
        K8sKind::ConfigureJetStream,
        |payload, ctx| {
            let K8sPayload::ConfigureJetStream(path) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            let report = crate::jetstream::configure(
                ctx.state.fs.as_ref(),
                &ctx.state.k3s,
                &forge_clients::jetstream::SystemJetStream,
                &path,
            )?;
            Ok(K8sResponse::JetStreamConfigured(report))
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_ORCHESTRATOR_DLQ_LIST, CONTRACT_VERSION)?,
        K8sKind::OrchestratorDlqList,
        |payload, ctx| {
            let K8sPayload::OrchestratorDlqList(limit) = payload else {
                unreachable!("bridge guarantees variant match");
            };
            let records = crate::jetstream::list_orchestrator_dlq(
                &ctx.state.k3s,
                &crate::jetstream::SystemOrchestratorDlqReader,
                limit,
            )?;
            Ok(K8sResponse::OrchestratorDeadLetters(records))
        },
    )?;
    builder.register(
        RouteKey::new(ROUTE_AGENT_SMOKE_CHECK, CONTRACT_VERSION)?,
        K8sKind::AgentSmokeCheck,
        |payload, ctx| {
            let K8sPayload::AgentSmokeCheck(agent) = payload else {
                unreachable!()
            };
            check_allowed_namespace(
                &ctx.state.config.k3s.allowed_namespaces,
                agent_smoke::NAMESPACE,
            )?;
            agent_smoke::check(&ctx.state.k3s, agent).map(K8sResponse::AgentSmokeCheck)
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
                target,
                tail_lines,
            } = payload
            else {
                unreachable!()
            };
            check_allowed_namespace(&ctx.state.config.k3s.allowed_namespaces, &namespace)?;
            let response = ctx.state.k3s.execute(K3sRequest::WorkloadLogs {
                namespace,
                release,
                container,
                target,
                tail_lines,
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
    runtime::register(&mut builder)?;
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
        RouteKey::new(ROUTE_HOST_SERVICE_CONTROL, CONTRACT_VERSION)?,
        K8sKind::ControlHostService,
        |payload, ctx| {
            let K8sPayload::ControlHostService { service, enabled } = payload else {
                unreachable!("bridge guarantees variant match");
            };
            let host = ctx.state.k3s.execute(K3sRequest::Hostname)?;
            if host.exit_code != 0 || host.stdout_str().trim() != "mission-control" {
                return Err(K8sError::Validation(
                    "host service control requires Mission Control".into(),
                ));
            }
            let result = ctx
                .state
                .k3s
                .execute(K3sRequest::ControlHostService { service, enabled })?;
            if result.exit_code != 0 {
                return Err(K8sError::CommandFailed {
                    command: format!("control host service {}", service.unit()),
                    exit_code: result.exit_code,
                    stderr: result.stderr,
                });
            }
            Ok(K8sResponse::HostServiceControlled { enabled })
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
    builder.register(
        RouteKey::new(ROUTE_MAC_NODE_VALIDATE_CONFIG, CONTRACT_VERSION)?,
        K8sKind::MacNodeValidateConfig,
        |payload, ctx| match payload {
            K8sPayload::MacNodeValidateConfig(path) => {
                let cfg = MacValidateConfigTask::new(Arc::clone(&ctx.state.fs)).run(path)?;
                let outbox_dir = cfg.resolved_outbox_dir();
                Ok(K8sResponse::MacNodeConfigValidated {
                    node_name: cfg.node_name,
                    egress_namespace: cfg.egress_namespace,
                    outbox_dir,
                    repos: cfg.repos.into_iter().map(|r| r.name).collect(),
                })
            }
            _ => unreachable!("bridge guarantees variant match"),
        },
    )?;

    Ok(Bridge::new(
        builder.freeze(),
        K8sAdmissionPolicy::from_config(config),
    ))
}
