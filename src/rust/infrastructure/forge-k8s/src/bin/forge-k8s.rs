//! Thin CLI composition root for `forge-k8s` operating through `PreparedGroup`,
//! `Registry::freeze()`, `FacadeProvider`, `Singleton` providers, and `Bridge`.

use forge_clients::boot::{FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsConfig, FsOps, FsRequest, FsResponse, FsService, SystemFsClient};
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService};
use forge_clients::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::Registry;
use forge_core::bridge::DispatchError;
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_k8s::assembly::register as register_k8s;
use forge_k8s::base_image;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_HELM_CONTRACT_CHECK, ROUTE_HELM_TEMPLATE, ROUTE_HELM_UNINSTALL,
    ROUTE_HELM_UPGRADE_INSTALL, ROUTE_K3S_INSTALL, ROUTE_K3S_LIVE_SMOKE, ROUTE_K3S_RESOURCES,
    ROUTE_K3S_SERVICE_HEALTH, ROUTE_K3S_STATUS, ROUTE_POSTGRES_HOST_CLIENTS_STOP,
    ROUTE_POSTGRES_HOST_FENCE, ROUTE_POSTGRES_HOST_MIGRATE, ROUTE_POSTGRES_INSTALL,
    ROUTE_POSTGRES_PLAN, ROUTE_POSTGRES_RENDER, ROUTE_POSTGRES_SCHEMA_APPLY,
    ROUTE_POSTGRES_SCHEMA_PREVIEW, ROUTE_POSTGRES_SQL,
};
use forge_k8s::bridge::{
    ROUTE_AGENT_SMOKE_CHECK, ROUTE_BASE_IMAGE_BUILD, ROUTE_BASE_IMAGE_IMPORT,
    ROUTE_BASE_IMAGE_PLAN, ROUTE_WORKLOAD_LOGS,
};
use forge_k8s::bridge::{
    ROUTE_HELM_STATUS, ROUTE_LOAD_BALANCER_PLAN, ROUTE_MCP_VERIFY_SECRET, ROUTE_REMOVE_FIXTURE,
    ROUTE_TUNNEL_APPLY, ROUTE_TUNNEL_PLAN,
};
use forge_k8s::bridge::{
    ROUTE_POSTGRES_MANAGER_CLEAN, ROUTE_POSTGRES_MANAGER_CREDENTIALS, ROUTE_TCP_FORWARD_APPLY,
    ROUTE_TCP_FORWARD_PLAN,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::describe::K8sCommandCatalog;
use forge_k8s::error::SCHEMA_VERIFY_INCOMPLETE_EXIT;
use forge_k8s::helm::postgres::POSTGRES_NAMESPACE;
use forge_k8s::helm::tasks::{
    HelmStatusInput, HelmTemplateInput, HelmUninstallInput, HelmUpgradeInstallInput,
};
use forge_k8s::k3s::{
    agent_job, release_snapshot, schema_pipeline::SchemaAction, tasks::K3sInstallInput,
};
use forge_k8s::load_balancer;
use forge_k8s::mcp_release::{TunnelInput, Verifiers};
use forge_k8s::port::{
    CliHelmClient, CliK3sClient, HostService, TcpHttpProbeClient, WorkloadLogTarget,
};
use forge_k8s::verify::contract::HelmContractCheckInput;
use forge_k8s::verify::health::HelmServiceHealthInput;
use forge_k8s::verify::smoke::LiveK3sSmokeInput;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

#[path = "forge_k8s/runtime.rs"]
mod runtime;

fn usage() -> &'static str {
    "Usage:
  forge-k8s describe
  forge-k8s validate-config <config.yaml>
  forge-k8s agent-job launch --agent <agent> --job <name> --brief <path> --results <filename> [--ref main|branch] [--dry-run]
  forge-k8s release-snapshot stage --commit <sha> --name <name>
  forge-k8s install --i-understand-host-install --version <tag> --installer-sha256 <hex> [--config <config.yaml>]
  forge-k8s status [--config <config.yaml>]
  forge-k8s runtime-release-stage [--role pg-proxy|ci|event-relay] [--main-action <uuid> (required for ci)] --artifact <path> --commit <main-sha> --sha256 <digest> --config <config.yaml>
  forge-k8s runtime-release-promote --role <role> --artifact <path> --commit <main-sha> --sha256 <digest> --main-action <id> --claim-uid <id> --values <yaml> --config <config.yaml>
  forge-k8s runtime-release-verify-ci --main-action <id> --artifact <path> --commit <main-sha> --sha256 <digest> --config <config.yaml>
  forge-k8s postgres-manager-clean-draft --claim-uid <uid> --config <config.yaml>
  forge-k8s postgres-manager-credentials --config <config.yaml>
  forge-k8s postgres-tcp-forward <plan|apply> --file <values.yaml> --config <config.yaml>
  forge-k8s postgres-host-fence --config <config.yaml>
  forge-k8s postgres-host-migrate --config <config.yaml>
  forge-k8s postgres-host-clients-stop
  forge-k8s host-service <ci|mcp|source-agent> <disable|enable>
  forge-k8s postgres-plan [--config <config.yaml>]
  forge-k8s postgres-install [--config <config.yaml>]
  forge-k8s postgres-schema-check [--sql-root <directory>]
  forge-k8s postgres-schema-render [--sql-root <directory>] --phase <name>
  forge-k8s postgres-schema-apply --pod <name> [--sql-root <directory>] [--config <config.yaml>]
  forge-k8s postgres-render --file <schema.yaml> [--config <config.yaml>]
  forge-k8s postgres-sql --file <script.yaml|script.sql> [--config <config.yaml>]
  forge-k8s resources [--config <config.yaml>]
  forge-k8s jetstream-configure --file <values.yaml> [--config <config.yaml>]
  forge-k8s orchestrator-dlq-list [--limit <count>] [--config <config.yaml>]
  forge-k8s mcp-verifier-secret --namespace <ns> --name <secret> --file <tokens.json> [--config <config.yaml>]
  forge-k8s base-image plan --file <values.yaml>
  forge-k8s base-image build --file <values.yaml> --archive <absolute-path.tar>
  forge-k8s base-image import --file <values.yaml> --archive <absolute-path.tar>
  forge-k8s workload-logs --namespace <ns> --release <name> --container <name> [--job] [--tail <lines>] [--config <config.yaml>]
  forge-k8s agent-smoke-check <codex|grok|agy|muse> [--config <config.yaml>]
  forge-k8s load-balancer plan --file <values.yaml> [--check-cluster] [--config <config.yaml>]
  forge-k8s load-balancer <apply|rollback> --file <values.yaml> --provider-file <tunnel.yaml> --api-token-file <path> [--config <config.yaml>]
  forge-k8s tunnel-origin --file <route.yaml> --api-token-file <path> [--apply] [--restore] [--config <config.yaml>]
  forge-k8s helm-render --release <name> --chart <dir> --namespace <ns> [--values <file> ...] [--config <config.yaml>]
  forge-k8s helm-apply --release <name> --chart <dir> --namespace <ns> [--values <file> ...] [--config <config.yaml>]
  forge-k8s fixture-remove --namespace <forge-name-fixture> --config <config.yaml>
  forge-k8s helm-status --release <name> --namespace <ns> [--config <config.yaml>]
  forge-k8s helm-remove --release <name> --namespace <ns> [--config <config.yaml>]
  forge-k8s helm-contract --release <name> --chart <dir> --namespace <ns> [--config <config.yaml>]
  forge-k8s health --release <name> --namespace <ns> [--config <config.yaml>]
  forge-k8s live-smoke --i-understand-live-cluster --namespace <ns> --release <name> --chart <dir> --host <host> --port <port> [--config <config.yaml>]"
}

fn load_config(fs: &dyn FsOps, path: Option<&str>) -> Result<K8sConfig, String> {
    let Some(p) = path else {
        let cfg = K8sConfig::default();
        cfg.validate().map_err(|e| e.to_string())?;
        return Ok(cfg);
    };
    let bytes = fs.read_bytes(PathBuf::from(p)).map_err(|e| e.to_string())?;
    let raw = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    K8sConfig::from_yaml_str(&raw).map_err(|e| e.to_string())
}

fn production_clients() -> FacadeConfig {
    FacadeConfig::default()
        .with_process(ProcessCoreMode::production(ProcessConfig::default()))
        .with_fs(FsCoreMode::production(FsConfig::default()))
}

fn run_operator_command(cmd: &str, args: &[String]) -> Result<(), String> {
    let clients = register_clients(production_clients()).map_err(|err| err.to_string())?;
    let frozen = Registry::new()
        .register(clients)
        .map_err(|err| err.reason().to_string())?
        .freeze()
        .map_err(|err| err.reason().to_string())?;
    let ((), factory) = frozen.into_factories();
    let facade = factory.create().map_err(|err| err.to_string())?;
    let process = facade.process().map_err(|err| err.to_string())?;
    let process = ProcessService::new(Arc::clone(process.raw()));
    if cmd == "agent-job" {
        print!("{}", agent_job::run(args, &process)?);
    } else {
        let fs = facade.fs().map_err(|err| err.to_string())?;
        let fs = FsService::new(Arc::clone(fs.raw()));
        println!("{}", release_snapshot::run(args, &fs, &process)?.display());
    }
    Ok(())
}

fn build_state(
    config: K8sConfig,
) -> Result<K8sBridgeState<CliK3sClient, CliHelmClient, TcpHttpProbeClient>, String> {
    let clients_group = register_clients(production_clients()).map_err(|e| e.to_string())?;
    let k8s_group = register_k8s(config.clone()).map_err(|e| e.to_string())?;

    let registry = Registry::new()
        .register(clients_group)
        .map_err(|r| r.reason().to_string())?
        .register(k8s_group)
        .map_err(|r| r.reason().to_string())?;
    let frozen = registry.freeze().map_err(|f| f.reason().to_string())?;
    let (((), facade_factory), k8s_factories) = frozen.into_factories();

    let facade = facade_factory.create().map_err(|e| e.to_string())?;
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(Arc::clone(
        facade.process().map_err(|e| e.to_string())?.raw(),
    )));
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::new(Arc::clone(
        facade.fs().map_err(|e| e.to_string())?.raw(),
    )));

    let k3s_provider = Singleton::new(
        k8s_factories
            .k3s
            .bind(Arc::clone(&proc_ops))
            .create()
            .map_err(|e| e.to_string())?,
    );
    let helm_provider = Singleton::new(
        k8s_factories
            .helm
            .bind(Arc::clone(&proc_ops))
            .create()
            .map_err(|e| e.to_string())?,
    );
    let k3s = k3s_provider.acquire().unwrap().clone();
    let helm = helm_provider.acquire().unwrap().clone();
    Ok(K8sBridgeState::new(
        config,
        k3s,
        helm,
        TcpHttpProbeClient::new(),
        fs_ops,
    ))
}

fn flag_value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn header(route: &str, id: &str) -> Result<Header, String> {
    let key = RouteKey::new(route, CONTRACT_VERSION).map_err(|e| e.to_string())?;
    Header::new(key, id).map_err(|e| e.to_string())
}

fn run() -> Result<ExitCode, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(usage().to_string());
    };
    if cmd == "-h" || cmd == "--help" {
        println!("{}", usage());
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(cmd, "agent-job" | "release-snapshot") {
        return Ok(match run_operator_command(cmd, &args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("forge-k8s {cmd}: {err}");
                ExitCode::from(2)
            }
        });
    }
    if cmd == "describe" {
        let catalog = K8sCommandCatalog;
        validate_descriptors(catalog.descriptors()).map_err(|e| e.to_string())?;
        let rows: Vec<serde_json::Value> = catalog
            .descriptors()
            .iter()
            .map(|d| serde_json::json!({ "name": d.name, "help": d.help, "arg_count": d.arguments.len() }))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(ExitCode::SUCCESS);
    }

    let bootstrap_fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    if cmd == "validate-config" {
        let path = args.get(1).ok_or_else(|| usage().to_string())?;
        let cfg = load_config(&bootstrap_fs, Some(path))?;
        println!(
            "valid config: node={} chart_root={}",
            cfg.k3s.node_name,
            cfg.helm.chart_root.display()
        );
        return Ok(ExitCode::SUCCESS);
    }

    let config = load_config(&bootstrap_fs, flag_value(&args, "--config"))?;
    let bridge = build_bridge(&config).map_err(|e| e.to_string())?;
    let state = build_state(config)?;

    match cmd {
        "install" => {
            if !args.iter().any(|arg| arg == "--i-understand-host-install") {
                return Err("install requires --i-understand-host-install".into());
            }
            let version = flag_value(&args, "--version").ok_or("missing --version")?;
            let digest =
                flag_value(&args, "--installer-sha256").ok_or("missing --installer-sha256")?;
            let FsResponse::Path(staging) = state
                .fs
                .execute(FsRequest::CreateTempDir {
                    parent: Some(PathBuf::from("/run")),
                    prefix: "forge-k8s-install".into(),
                })
                .map_err(|err| {
                    format!("cannot stage K3s installer under /run (run as root): {err}")
                })?
            else {
                return Err("unexpected installer staging response".into());
            };
            let fs = Arc::clone(&state.fs);
            let env = Envelope::new(
                header(ROUTE_K3S_INSTALL, "cli-install")?,
                K8sPayload::K3sInstall(K3sInstallInput {
                    installer_sha256: Some(digest.to_string()),
                    staged_installer_path: staging.join("install.sh"),
                    version: Some(version.to_string()),
                    ..K3sInstallInput::default()
                }),
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext {
                    allow_mutation: true,
                    ..K8sCallerContext::read_only()
                },
                state,
            };
            let result = bridge.dispatch(env, &ctx);
            let cleanup = fs.execute(FsRequest::RemoveDirAll(staging));
            let out = result.map_err(|e| e.to_string())?;
            cleanup.map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "runtime-release-stage" | "runtime-release-verify-ci" | "runtime-release-promote" => {
            let (route, payload) = runtime::parse(cmd, &args)?;
            let env = Envelope::new(header(route, cmd)?, payload);
            let caller = K8sCallerContext {
                allow_mutation: true,
                ..K8sCallerContext::read_only()
            };
            let result = bridge
                .dispatch(env, &K8sBridgeContext { caller, state })
                .map_err(|err| err.to_string())?;
            let report = match result.payload {
                K8sResponse::RuntimeRelease(report) => serde_json::to_string_pretty(&report),
                K8sResponse::RuntimeReleasePromotion(report) => {
                    serde_json::to_string_pretty(&report)
                }
                K8sResponse::RuntimeCiSmoke(report) => serde_json::to_string_pretty(&report),
                _ => return Err("unexpected runtime release response".into()),
            };
            println!("{}", report.map_err(|err| err.to_string())?);
        }
        "postgres-manager-clean-draft" => {
            flag_value(&args, "--config").ok_or("missing --config")?;
            let uid = flag_value(&args, "--claim-uid").ok_or("missing --claim-uid")?;
            let envelope = Envelope::new(
                header(ROUTE_POSTGRES_MANAGER_CLEAN, cmd)?,
                K8sPayload::CleanPostgresManagerDraft(uid.into()),
            );
            let caller = K8sCallerContext::mutating_namespace(POSTGRES_NAMESPACE);
            bridge
                .dispatch(envelope, &K8sBridgeContext { caller, state })
                .map_err(|err| err.to_string())?;
            println!("Removed the unused PostgreSQL manager draft storage object.");
        }
        "postgres-manager-credentials" => {
            flag_value(&args, "--config").ok_or("missing --config")?;
            let envelope = Envelope::new(
                header(ROUTE_POSTGRES_MANAGER_CREDENTIALS, cmd)?,
                K8sPayload::PostgresManagerCredentials,
            );
            let caller = K8sCallerContext {
                target_namespace: Some(POSTGRES_NAMESPACE.into()),
                ..K8sCallerContext::read_only()
            };
            let out = bridge
                .dispatch(envelope, &K8sBridgeContext { caller, state })
                .map_err(|err| err.to_string())?;
            if let K8sResponse::PostgresManagerCredentials(data) = out.payload {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).map_err(|_| "cannot serialize handoff")?
                );
            }
        }
        "postgres-tcp-forward" => {
            use forge_k8s::tcp_forward::Action;
            let (route, action) = match args.get(1).map(String::as_str) {
                Some("plan") => (ROUTE_TCP_FORWARD_PLAN, Action::Plan),
                Some("apply") => (ROUTE_TCP_FORWARD_APPLY, Action::Apply),
                _ => return Err("postgres-tcp-forward requires plan or apply".into()),
            };
            let file = flag_value(&args, "--file").ok_or("missing --file")?;
            flag_value(&args, "--config").ok_or("missing --config")?;
            let caller = K8sCallerContext {
                allow_mutation: action == Action::Apply,
                ..K8sCallerContext::read_only()
            };
            let input = K8sPayload::TcpForward(file.into(), action);
            let env = Envelope::new(header(route, cmd)?, input);
            let out = bridge
                .dispatch(env, &K8sBridgeContext { caller, state })
                .map_err(|err| err.to_string())?;
            if let K8sResponse::TcpForward(report) = out.payload {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
                );
            }
        }
        "postgres-host-migrate" | "postgres-host-fence" => {
            if args.len() != 3 || args[1] != "--config" {
                return Err(format!("usage: forge-k8s {cmd} --config <config.yaml>"));
            }
            let (route, payload) = if cmd == "postgres-host-migrate" {
                (ROUTE_POSTGRES_HOST_MIGRATE, K8sPayload::MigrateHostPostgres)
            } else {
                (
                    ROUTE_POSTGRES_HOST_FENCE,
                    K8sPayload::FenceHostPostgresSource,
                )
            };
            let env = Envelope::new(header(route, cmd)?, payload);
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext {
                    allow_mutation: true,
                    ..K8sCallerContext::read_only()
                },
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            if matches!(out.payload, K8sResponse::HostPostgresSourceFenced) {
                println!("Stopped and masked the old host PostgreSQL service.");
            }
            if let K8sResponse::HostPostgresMigrated(backup) = out.payload {
                println!(
                    "Verified PostgreSQL migration. Private backup at {}",
                    backup.display()
                );
            }
        }
        "host-service" | "host-ci-service" => {
            const USAGE: &str =
                "usage: forge-k8s host-service <ci|mcp|source-agent> <disable|enable>";
            let (service, action) = match args.as_slice() {
                [_, action] if cmd == "host-ci-service" => (HostService::Ci, action),
                [_, role, action] if cmd == "host-service" => {
                    let service = match role.as_str() {
                        "ci" => HostService::Ci,
                        "mcp" => HostService::Mcp,
                        "source-agent" => HostService::SourceAgent,
                        _ => return Err(USAGE.into()),
                    };
                    (service, action)
                }
                _ => return Err(USAGE.into()),
            };
            let enabled = match action.as_str() {
                "enable" => true,
                "disable" => false,
                _ => return Err(USAGE.into()),
            };
            let env = Envelope::new(
                header(forge_k8s::bridge::ROUTE_HOST_SERVICE_CONTROL, cmd)?,
                K8sPayload::ControlHostService { service, enabled },
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext {
                    allow_mutation: true,
                    ..K8sCallerContext::read_only()
                },
                state,
            };
            bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!("Host {service:?} service enabled: {enabled}");
        }
        "postgres-host-clients-stop" => {
            if args.len() != 1 {
                return Err("usage: forge-k8s postgres-host-clients-stop".into());
            }
            let env = Envelope::new(
                header(ROUTE_POSTGRES_HOST_CLIENTS_STOP, cmd)?,
                K8sPayload::StopHostPostgresClients,
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext {
                    allow_mutation: true,
                    ..K8sCallerContext::read_only()
                },
                state,
            };
            bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!("Stopped Mission Control PostgreSQL client services.");
        }
        "postgres-schema-check" | "postgres-schema-render" | "postgres-schema-apply" => {
            let path = PathBuf::from(
                flag_value(&args, "--sql-root")
                    .unwrap_or("src/resources/deploy/mission-control/sql"),
            );
            let (action, route, caller) = match cmd {
                "postgres-schema-apply" => (
                    SchemaAction::Apply {
                        pod: flag_value(&args, "--pod").ok_or("missing --pod")?.into(),
                    },
                    ROUTE_POSTGRES_SCHEMA_APPLY,
                    K8sCallerContext::mutating_namespace(POSTGRES_NAMESPACE),
                ),
                "postgres-schema-render" => (
                    SchemaAction::Render(
                        flag_value(&args, "--phase")
                            .ok_or("missing --phase")?
                            .into(),
                    ),
                    ROUTE_POSTGRES_SCHEMA_PREVIEW,
                    K8sCallerContext::read_only(),
                ),
                _ => (
                    SchemaAction::Check,
                    ROUTE_POSTGRES_SCHEMA_PREVIEW,
                    K8sCallerContext::read_only(),
                ),
            };
            let env = Envelope::new(
                header(route, cmd)?,
                K8sPayload::PostgresSchema(path, action),
            );
            let ctx = K8sBridgeContext { caller, state };
            let out = match bridge.dispatch(env, &ctx) {
                Ok(out) => out,
                Err(ref err @ DispatchError::Handler(ref failure))
                    if failure.cli_exit_code() == SCHEMA_VERIFY_INCOMPLETE_EXIT =>
                {
                    eprintln!("forge-k8s: {err}");
                    return Ok(ExitCode::from(SCHEMA_VERIFY_INCOMPLETE_EXIT));
                }
                Err(err) => return Err(err.to_string()),
            };
            if let K8sResponse::PostgresSchema(report) = out.payload {
                if let Some(sql) = report.sql {
                    print!("{sql}");
                } else {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                    );
                }
            }
        }
        "postgres-render" | "postgres-sql" => {
            let path = PathBuf::from(flag_value(&args, "--file").ok_or("missing --file")?);
            let (route, payload, caller) = if cmd == "postgres-render" {
                (
                    ROUTE_POSTGRES_RENDER,
                    K8sPayload::PostgresRender(path),
                    K8sCallerContext::read_only(),
                )
            } else {
                (
                    ROUTE_POSTGRES_SQL,
                    K8sPayload::PostgresSql(path),
                    K8sCallerContext::mutating_namespace(POSTGRES_NAMESPACE),
                )
            };
            let env = Envelope::new(header(route, cmd)?, payload);
            let ctx = K8sBridgeContext { caller, state };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            if let K8sResponse::PostgresRender(report) = &out.payload {
                print!("{}", report.sql);
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
                );
            }
        }
        "postgres-plan" | "postgres-install" => {
            let (route, payload, caller) = if cmd == "postgres-plan" {
                (
                    ROUTE_POSTGRES_PLAN,
                    K8sPayload::PostgresPlan,
                    K8sCallerContext::read_only(),
                )
            } else {
                (
                    ROUTE_POSTGRES_INSTALL,
                    K8sPayload::PostgresInstall,
                    K8sCallerContext::mutating_namespace(POSTGRES_NAMESPACE),
                )
            };
            let env = Envelope::new(header(route, cmd)?, payload);
            let ctx = K8sBridgeContext { caller, state };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "status" => {
            let env = Envelope::new(
                header(ROUTE_K3S_STATUS, "cli-status")?,
                K8sPayload::K3sStatus,
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::read_only(),
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "resources" => {
            let env = Envelope::new(
                header(ROUTE_K3S_RESOURCES, "cli-resources")?,
                K8sPayload::K3sResources,
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::read_only(),
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "agent-smoke-check" => {
            let agent = args
                .get(1)
                .ok_or_else(|| usage().to_string())?
                .parse::<forge_k8s::agent_smoke::Agent>()
                .map_err(|err| err.to_string())?;
            let mut caller = K8sCallerContext::read_only();
            caller.target_namespace = Some(forge_k8s::agent_smoke::NAMESPACE.into());
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(
                header(ROUTE_AGENT_SMOKE_CHECK, cmd)?,
                K8sPayload::AgentSmokeCheck(agent),
            );
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result.payload).map_err(|err| err.to_string())?
            );
        }
        "base-image" | "workload-logs" => {
            let mut caller = K8sCallerContext::read_only();
            let (route, payload) = if cmd == "workload-logs" {
                (
                    ROUTE_WORKLOAD_LOGS,
                    K8sPayload::WorkloadLogs {
                        namespace: flag_value(&args, "--namespace")
                            .ok_or("missing --namespace")?
                            .into(),
                        release: flag_value(&args, "--release")
                            .ok_or("missing --release")?
                            .into(),
                        container: flag_value(&args, "--container")
                            .ok_or("missing --container")?
                            .into(),
                        tail_lines: if args.iter().any(|arg| arg == "--tail") {
                            flag_value(&args, "--tail")
                                .ok_or("missing --tail line count")?
                                .parse::<u32>()
                                .map_err(|_| "--tail must be a nonnegative line count")?
                        } else {
                            100
                        },
                        target: if args.iter().any(|arg| arg == "--job") {
                            WorkloadLogTarget::Job
                        } else {
                            WorkloadLogTarget::Deployment
                        },
                    },
                )
            } else {
                let file = || {
                    flag_value(&args, "--file")
                        .map(PathBuf::from)
                        .ok_or("missing --file")
                };
                let archive = || {
                    flag_value(&args, "--archive")
                        .map(PathBuf::from)
                        .ok_or("missing --archive")
                };
                match args.get(1).map(String::as_str) {
                    Some("plan") => (ROUTE_BASE_IMAGE_PLAN, K8sPayload::BaseImagePlan(file()?)),
                    Some("build") => {
                        caller.allow_mutation = true;
                        (
                            ROUTE_BASE_IMAGE_BUILD,
                            K8sPayload::BaseImageBuild(base_image::BuildInput {
                                file: file()?,
                                archive: archive()?,
                            }),
                        )
                    }
                    Some("import") => {
                        caller.allow_mutation = true;
                        (
                            ROUTE_BASE_IMAGE_IMPORT,
                            K8sPayload::BaseImageImport(base_image::BuildInput {
                                file: file()?,
                                archive: archive()?,
                            }),
                        )
                    }
                    _ => return Err("expected plan, build or import".into()),
                }
            };
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(header(route, cmd)?, payload);
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            match result.payload {
                K8sResponse::WorkloadLogs(logs) => print!("{logs}"),
                K8sResponse::BaseImageImported => println!("Imported OCI archive into K3s."),
                response => println!(
                    "{}",
                    serde_json::to_string_pretty(&response).map_err(|err| err.to_string())?
                ),
            }
        }
        "load-balancer" => {
            let file = PathBuf::from(flag_value(&args, "--file").ok_or("missing --file")?);
            let action = args
                .get(1)
                .ok_or("expected plan, apply or rollback")?
                .as_str();
            let mut caller = K8sCallerContext::read_only();
            let (route, payload) = match action {
                "plan" => (
                    ROUTE_LOAD_BALANCER_PLAN,
                    K8sPayload::LoadBalancerPlan(load_balancer::PlanInput {
                        file,
                        check_cluster: args.iter().any(|arg| arg == "--check-cluster"),
                    }),
                ),
                "apply" | "rollback" => {
                    caller.allow_mutation = true;
                    (
                        ROUTE_TUNNEL_APPLY,
                        K8sPayload::TunnelApply(TunnelInput {
                            file,
                            provider_file: Some(PathBuf::from(
                                flag_value(&args, "--provider-file")
                                    .ok_or("missing --provider-file")?,
                            )),
                            token_file: PathBuf::from(
                                flag_value(&args, "--api-token-file")
                                    .ok_or("missing --api-token-file")?,
                            ),
                            apply: true,
                            restore: action == "rollback",
                        }),
                    )
                }
                _ => return Err("expected plan, apply or rollback".into()),
            };
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(header(route, cmd)?, payload);
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result.payload).map_err(|err| err.to_string())?
            );
        }
        "jetstream-configure" => {
            let path = PathBuf::from(flag_value(&args, "--file").ok_or("missing --file")?);
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::mutating_namespace(forge_k8s::jetstream::NAMESPACE),
                state,
            };
            let route = forge_k8s::bridge::ROUTE_JETSTREAM_CONFIGURE;
            let reply = bridge
                .dispatch(
                    Envelope::new(header(route, cmd)?, K8sPayload::ConfigureJetStream(path)),
                    &ctx,
                )
                .map_err(|err| err.to_string())?;
            if let K8sResponse::JetStreamConfigured(report) = reply.payload {
                println!(
                    "JetStream configured with {} task, {} release and {} workspace consumers.",
                    report.task_consumers, report.release_consumers, report.workspace_consumers
                );
            }
        }
        "orchestrator-dlq-list" => {
            let limit = match flag_value(&args, "--limit") {
                Some(raw) => raw
                    .parse::<usize>()
                    .map_err(|_| "--limit must be a positive integer")?,
                None => forge_k8s::runtime_release::orchestrator::ORCHESTRATOR_DLQ_DEFAULT_LIMIT,
            };
            let mut caller = K8sCallerContext::read_only();
            caller.target_namespace = Some(forge_k8s::jetstream::NAMESPACE.into());
            let ctx = K8sBridgeContext { caller, state };
            let route = forge_k8s::bridge::ROUTE_ORCHESTRATOR_DLQ_LIST;
            let reply = bridge
                .dispatch(
                    Envelope::new(header(route, cmd)?, K8sPayload::OrchestratorDlqList(limit)),
                    &ctx,
                )
                .map_err(|err| err.to_string())?;
            if let K8sResponse::OrchestratorDeadLetters(records) = reply.payload {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&records).map_err(|err| err.to_string())?
                );
            }
        }
        "mcp-verifier-secret" | "tunnel-origin" => {
            let path = PathBuf::from(flag_value(&args, "--file").ok_or("missing --file")?);
            let (route, payload, caller) = if cmd == "mcp-verifier-secret" {
                let namespace = flag_value(&args, "--namespace").ok_or("missing --namespace")?;
                (
                    ROUTE_MCP_VERIFY_SECRET,
                    K8sPayload::McpVerifierSecret(Verifiers {
                        namespace: namespace.into(),
                        name: flag_value(&args, "--name").ok_or("missing --name")?.into(),
                        file: path,
                    }),
                    K8sCallerContext::mutating_namespace(namespace),
                )
            } else {
                let apply = args.iter().any(|arg| arg == "--apply");
                let input = TunnelInput {
                    file: path,
                    provider_file: None,
                    token_file: PathBuf::from(
                        flag_value(&args, "--api-token-file").ok_or("missing --api-token-file")?,
                    ),
                    restore: args.iter().any(|arg| arg == "--restore"),
                    apply,
                };
                let mut caller = K8sCallerContext::read_only();
                caller.allow_mutation = apply;
                if apply {
                    (ROUTE_TUNNEL_APPLY, K8sPayload::TunnelApply(input), caller)
                } else {
                    (ROUTE_TUNNEL_PLAN, K8sPayload::TunnelPlan(input), caller)
                }
            };
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(header(route, cmd)?, payload);
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            if cmd == "mcp-verifier-secret" {
                println!("Applied verifier Secret.");
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result.payload).map_err(|err| err.to_string())?
                );
            }
        }
        "fixture-remove" => {
            let namespace = flag_value(&args, "--namespace").ok_or("missing --namespace")?;
            let caller = K8sCallerContext::mutating_namespace(namespace);
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(
                header(ROUTE_REMOVE_FIXTURE, cmd)?,
                K8sPayload::RemoveFixture(namespace.into()),
            );
            bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            println!("Removed fixture namespace {namespace}.");
        }
        "helm-status" => {
            let input = HelmStatusInput {
                release: flag_value(&args, "--release")
                    .ok_or("missing --release")?
                    .into(),
                namespace: flag_value(&args, "--namespace")
                    .ok_or("missing --namespace")?
                    .into(),
            };
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::read_only(),
                state,
            };
            let request = Envelope::new(
                header(ROUTE_HELM_STATUS, cmd)?,
                K8sPayload::HelmStatus(input),
            );
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result.payload).map_err(|err| err.to_string())?
            );
        }
        "helm-render" | "helm-apply" | "helm-remove" => {
            let release = flag_value(&args, "--release")
                .ok_or("missing --release")?
                .to_owned();
            let namespace = flag_value(&args, "--namespace")
                .ok_or("missing --namespace")?
                .to_owned();
            let caller = if cmd == "helm-render" {
                K8sCallerContext::read_only()
            } else {
                K8sCallerContext::mutating_namespace(&namespace)
            };
            let (route, payload) = if cmd == "helm-remove" {
                (
                    ROUTE_HELM_UNINSTALL,
                    K8sPayload::HelmUninstall(HelmUninstallInput {
                        release,
                        namespace,
                        ignore_not_found: true,
                        wait: true,
                        timeout_secs: 180,
                    }),
                )
            } else {
                let chart_dir =
                    PathBuf::from(flag_value(&args, "--chart").ok_or("missing --chart")?);
                let values_files = args
                    .windows(2)
                    .filter(|pair| pair[0] == "--values")
                    .map(|pair| PathBuf::from(&pair[1]))
                    .collect();
                if cmd == "helm-render" {
                    (
                        ROUTE_HELM_TEMPLATE,
                        K8sPayload::HelmTemplate(HelmTemplateInput {
                            release,
                            namespace,
                            chart_dir,
                            values_files,
                            set_values: Default::default(),
                            set_string_values: Default::default(),
                        }),
                    )
                } else {
                    (
                        ROUTE_HELM_UPGRADE_INSTALL,
                        K8sPayload::HelmUpgradeInstall(HelmUpgradeInstallInput {
                            release,
                            namespace,
                            chart_dir,
                            values_files,
                            set_values: Default::default(),
                            set_string_values: Default::default(),
                            dry_run: false,
                            atomic: true,
                            wait: true,
                            timeout_secs: 180,
                            create_namespace: true,
                        }),
                    )
                }
            };
            let ctx = K8sBridgeContext { caller, state };
            let request = Envelope::new(header(route, cmd)?, payload);
            let result = bridge
                .dispatch(request, &ctx)
                .map_err(|err| err.to_string())?;
            match result.payload {
                K8sResponse::HelmTemplate(report) => {
                    for document in
                        forge_k8s::helm::parse::parse_rendered_documents(&report.manifest_yaml)
                            .map_err(|err| err.to_string())?
                    {
                        if document["kind"].as_str() != Some("Secret") {
                            let yaml = serde_yaml_ng::to_string(&document)
                                .map_err(|err| err.to_string())?;
                            print!("---\n{yaml}");
                        }
                    }
                }
                K8sResponse::HelmUpgradeInstall(report) => {
                    println!("Applied {}/{}.", report.namespace, report.release)
                }
                K8sResponse::HelmUninstall(report) => {
                    println!("Removed {}/{}.", report.namespace, report.release)
                }
                _ => return Err("unexpected Helm response".into()),
            }
        }
        "helm-contract" => {
            let release = flag_value(&args, "--release").ok_or("missing --release")?;
            let chart = flag_value(&args, "--chart").ok_or("missing --chart")?;
            let namespace = flag_value(&args, "--namespace").unwrap_or("mission-control");
            let mut input = HelmContractCheckInput::for_chart(release, chart, namespace);
            let env = Envelope::new(
                header(ROUTE_HELM_CONTRACT_CHECK, "cli-contract")?,
                K8sPayload::HelmContractCheck(input),
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::read_only(),
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "health" => {
            let release = flag_value(&args, "--release").ok_or("missing --release")?;
            let namespace = flag_value(&args, "--namespace").unwrap_or("mission-control");
            let env = Envelope::new(
                header(ROUTE_K3S_SERVICE_HEALTH, "cli-health")?,
                K8sPayload::K3sServiceHealth(HelmServiceHealthInput {
                    release: release.to_string(),
                    namespace: namespace.to_string(),
                    label_selector: None,
                }),
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext::read_only(),
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        "live-smoke" => {
            let opt_in = args.iter().any(|a| a == "--i-understand-live-cluster");
            let namespace = flag_value(&args, "--namespace").ok_or("missing --namespace")?;
            let release = flag_value(&args, "--release").ok_or("missing --release")?;
            let chart = flag_value(&args, "--chart").ok_or("missing --chart")?;
            let host = flag_value(&args, "--host").unwrap_or("127.0.0.1");
            let port: u16 = flag_value(&args, "--port")
                .unwrap_or("8080")
                .parse()
                .map_err(|e| format!("invalid --port: {e}"))?;
            let env = Envelope::new(
                header(ROUTE_K3S_LIVE_SMOKE, "cli-smoke")?,
                K8sPayload::K3sLiveSmoke(LiveK3sSmokeInput {
                    opt_in_live_cluster: opt_in,
                    release: release.to_string(),
                    namespace: namespace.to_string(),
                    chart_dir: PathBuf::from(chart),
                    values_files: Vec::new(),
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                    probe_host: host.to_string(),
                    probe_port: port,
                    probe_timeout_ms: 3_000,
                    wait_timeout_secs: 90,
                    require_network_policy: true,
                    keep_namespace: false,
                    receipt_output_path: None,
                }),
            );
            let ctx = K8sBridgeContext {
                caller: K8sCallerContext {
                    authenticated: true,
                    target_namespace: Some(namespace.to_string()),
                    allow_mutation: true,
                    allow_dry_run_only: false,
                    allow_ephemeral_smoke_namespace: true,
                },
                state,
            };
            let out = bridge.dispatch(env, &ctx).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&out.payload).map_err(|e| e.to_string())?
            );
        }
        _ => return Err(usage().to_string()),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("forge-k8s: {err}");
            ExitCode::FAILURE
        }
    }
}
