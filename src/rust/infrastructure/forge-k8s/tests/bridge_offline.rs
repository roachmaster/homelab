use forge_clients::fs::{FsOps, FsService, MemoryFsClient};
use forge_core::ingress::{Envelope, Header, Payload, RouteKey};
use forge_core::io_client::IoClient;
use forge_k8s::agent_smoke::Agent;
use forge_k8s::base_image::BuildInput;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sKind, K8sPayload,
    K8sResponse, CONTRACT_VERSION, ROUTE_AGENT_SMOKE_CHECK, ROUTE_BASE_IMAGE_BUILD,
    ROUTE_BASE_IMAGE_IMPORT, ROUTE_BASE_IMAGE_PLAN, ROUTE_HELM_CONTRACT_CHECK,
    ROUTE_HELM_INSTALL_CLI, ROUTE_HELM_STATUS, ROUTE_HELM_TEMPLATE, ROUTE_HELM_UNINSTALL,
    ROUTE_HELM_UPGRADE_INSTALL, ROUTE_HOST_SERVICE_CONTROL, ROUTE_JETSTREAM_CONFIGURE,
    ROUTE_K3S_INSTALL, ROUTE_K3S_KUBECONFIG, ROUTE_K3S_LIVE_SMOKE, ROUTE_K3S_NAMESPACES,
    ROUTE_K3S_RESOURCES, ROUTE_K3S_SERVICE_HEALTH, ROUTE_K3S_STATUS, ROUTE_LOAD_BALANCER_PLAN,
    ROUTE_MCP_VERIFY_SECRET, ROUTE_ORCHESTRATOR_DLQ_LIST, ROUTE_POSTGRES_HOST_CLIENTS_STOP,
    ROUTE_POSTGRES_HOST_FENCE, ROUTE_POSTGRES_HOST_MIGRATE, ROUTE_POSTGRES_INSTALL,
    ROUTE_POSTGRES_MANAGER_CLEAN, ROUTE_POSTGRES_MANAGER_CREDENTIALS, ROUTE_POSTGRES_PLAN,
    ROUTE_POSTGRES_RENDER, ROUTE_POSTGRES_SCHEMA_APPLY, ROUTE_POSTGRES_SCHEMA_PREVIEW,
    ROUTE_POSTGRES_SQL, ROUTE_REMOVE_FIXTURE, ROUTE_RUNTIME_RELEASE_PROMOTE,
    ROUTE_RUNTIME_RELEASE_STAGE, ROUTE_RUNTIME_RELEASE_VERIFY_CI, ROUTE_TCP_FORWARD_APPLY,
    ROUTE_TCP_FORWARD_PLAN, ROUTE_TUNNEL_APPLY, ROUTE_TUNNEL_PLAN, ROUTE_WORKLOAD_LOGS,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::helm::tasks::{
    HelmStatusInput, HelmTemplateInput, HelmUninstallInput, HelmUpgradeInstallInput,
};
use forge_k8s::k3s::schema_pipeline::SchemaAction;
use forge_k8s::k3s::tasks::{
    HelmInstallCliInput, K3sInstallInput, K3sKubeconfigInput, K3sNamespacesInput,
};
use forge_k8s::load_balancer::PlanInput;
use forge_k8s::mcp_release::{TunnelInput, Verifiers};
use forge_k8s::port::{HostService, NoopSleeper, WorkloadLogTarget};
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use forge_k8s::tcp_forward::Action;
use forge_k8s::verify::contract::HelmContractCheckInput;
use forge_k8s::verify::health::HelmServiceHealthInput;
use forge_k8s::verify::smoke::LiveK3sSmokeInput;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

fn config_with_chart_root() -> K8sConfig {
    let mut cfg = K8sConfig::default();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/k8s/charts")
        .canonicalize()
        .unwrap();
    cfg.helm.chart_root = root;
    cfg.k3s.allowed_namespaces.push("forge-hello".into());
    cfg.helm.allowed_namespaces.push("forge-hello".into());
    cfg
}

fn state_for(
    cfg: K8sConfig,
    cluster: &RecordedLiveSmokeCluster,
) -> K8sBridgeState<
    forge_k8s::RecordedK3sClient,
    forge_k8s::RecordedHelmClient,
    forge_k8s::RecordedHttpProbeClient,
> {
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    K8sBridgeState {
        config: cfg,
        k3s: cluster.k3s(),
        helm: cluster.helm(),
        http: cluster.http(),
        fs,
        sleeper: Arc::new(NoopSleeper),
    }
}

fn hdr(route: &str) -> Header {
    Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), "req-1").unwrap()
}

#[test]
fn payload_kind_matches_every_variant() {
    let pb = PathBuf::from("/tmp/x");
    let bi = BuildInput {
        file: pb.clone(),
        archive: pb.clone(),
    };
    let pairs = [
        (
            K8sPayload::ConfigureJetStream(pb.clone()),
            K8sKind::ConfigureJetStream,
        ),
        (
            K8sPayload::OrchestratorDlqList(50),
            K8sKind::OrchestratorDlqList,
        ),
        (K8sPayload::K3sStatus, K8sKind::K3sStatus),
        (K8sPayload::K3sResources, K8sKind::K3sResources),
        (
            K8sPayload::K3sNamespaces(K3sNamespacesInput { namespaces: vec![] }),
            K8sKind::K3sNamespaces,
        ),
        (
            K8sPayload::K3sKubeconfig(K3sKubeconfigInput {
                source_path: pb.clone(),
                api_host: "127.0.0.1".into(),
            }),
            K8sKind::K3sKubeconfig,
        ),
        (
            K8sPayload::K3sInstall(K3sInstallInput::default()),
            K8sKind::K3sInstall,
        ),
        (
            K8sPayload::HelmInstallCli(HelmInstallCliInput::default()),
            K8sKind::HelmInstallCli,
        ),
        (
            K8sPayload::RemoveFixture("forge-a-fixture".into()),
            K8sKind::RemoveFixture,
        ),
        (
            K8sPayload::McpVerifierSecret(Verifiers {
                namespace: "cicd".into(),
                name: "forge-mcp-verifiers".into(),
                file: pb.clone(),
            }),
            K8sKind::McpVerifierSecret,
        ),
        (
            K8sPayload::BaseImagePlan(pb.clone()),
            K8sKind::BaseImagePlan,
        ),
        (
            K8sPayload::BaseImageBuild(bi.clone()),
            K8sKind::BaseImageBuild,
        ),
        (K8sPayload::BaseImageImport(bi), K8sKind::BaseImageImport),
        (
            K8sPayload::WorkloadLogs {
                namespace: "cicd".into(),
                release: "r".into(),
                container: "c".into(),
                target: WorkloadLogTarget::Pod,
                tail_lines: 5,
            },
            K8sKind::WorkloadLogs,
        ),
        (
            K8sPayload::AgentSmokeCheck(Agent::Codex),
            K8sKind::AgentSmokeCheck,
        ),
        (
            K8sPayload::LoadBalancerPlan(PlanInput {
                file: pb.clone(),
                check_cluster: false,
            }),
            K8sKind::LoadBalancerPlan,
        ),
        (
            K8sPayload::TunnelPlan(TunnelInput {
                file: pb.clone(),
                token_file: pb.clone(),
                provider_file: None,
                apply: false,
                restore: false,
            }),
            K8sKind::TunnelPlan,
        ),
        (
            K8sPayload::TunnelApply(TunnelInput {
                file: pb.clone(),
                token_file: pb.clone(),
                provider_file: None,
                apply: true,
                restore: false,
            }),
            K8sKind::TunnelApply,
        ),
        (K8sPayload::PostgresPlan, K8sKind::PostgresPlan),
        (K8sPayload::PostgresInstall, K8sKind::PostgresInstall),
        (
            K8sPayload::PostgresRender(pb.clone()),
            K8sKind::PostgresRender,
        ),
        (K8sPayload::PostgresSql(pb.clone()), K8sKind::PostgresSql),
        (
            K8sPayload::StopHostPostgresClients,
            K8sKind::StopHostPostgresClients,
        ),
        (
            K8sPayload::MigrateHostPostgres,
            K8sKind::MigrateHostPostgres,
        ),
        (
            K8sPayload::PostgresManagerCredentials,
            K8sKind::PostgresManagerCredentials,
        ),
        (
            K8sPayload::CleanPostgresManagerDraft("u".into()),
            K8sKind::CleanPostgresManagerDraft,
        ),
        (
            K8sPayload::TcpForward(pb.clone(), Action::Plan),
            K8sKind::TcpForwardPlan,
        ),
        (
            K8sPayload::TcpForward(pb.clone(), Action::Apply),
            K8sKind::TcpForwardApply,
        ),
        (
            K8sPayload::FenceHostPostgresSource,
            K8sKind::FenceHostPostgresSource,
        ),
        (
            K8sPayload::PostgresSchema(pb.clone(), SchemaAction::Check),
            K8sKind::PostgresSchemaPreview,
        ),
        (
            K8sPayload::PostgresSchema(pb, SchemaAction::Apply { pod: "p".into() }),
            K8sKind::PostgresSchemaApply,
        ),
        (
            K8sPayload::ControlHostService {
                service: HostService::Ci,
                enabled: true,
            },
            K8sKind::ControlHostService,
        ),
    ];
    for (p, k) in pairs {
        assert_eq!(p.kind(), k);
    }
    let _ = (
        ROUTE_K3S_NAMESPACES,
        ROUTE_K3S_KUBECONFIG,
        ROUTE_K3S_INSTALL,
        ROUTE_HELM_INSTALL_CLI,
        ROUTE_REMOVE_FIXTURE,
        ROUTE_MCP_VERIFY_SECRET,
        ROUTE_BASE_IMAGE_PLAN,
        ROUTE_BASE_IMAGE_BUILD,
        ROUTE_BASE_IMAGE_IMPORT,
        ROUTE_WORKLOAD_LOGS,
        ROUTE_AGENT_SMOKE_CHECK,
        ROUTE_LOAD_BALANCER_PLAN,
        ROUTE_TUNNEL_PLAN,
        ROUTE_TUNNEL_APPLY,
        ROUTE_POSTGRES_PLAN,
        ROUTE_POSTGRES_INSTALL,
        ROUTE_POSTGRES_RENDER,
        ROUTE_POSTGRES_SCHEMA_APPLY,
        ROUTE_POSTGRES_SCHEMA_PREVIEW,
        ROUTE_POSTGRES_SQL,
        ROUTE_POSTGRES_HOST_CLIENTS_STOP,
        ROUTE_POSTGRES_HOST_FENCE,
        ROUTE_POSTGRES_HOST_MIGRATE,
        ROUTE_POSTGRES_MANAGER_CLEAN,
        ROUTE_POSTGRES_MANAGER_CREDENTIALS,
        ROUTE_HOST_SERVICE_CONTROL,
        ROUTE_RUNTIME_RELEASE_PROMOTE,
        ROUTE_RUNTIME_RELEASE_STAGE,
        ROUTE_RUNTIME_RELEASE_VERIFY_CI,
        ROUTE_TCP_FORWARD_APPLY,
        ROUTE_TCP_FORWARD_PLAN,
        ROUTE_JETSTREAM_CONFIGURE,
        ROUTE_ORCHESTRATOR_DLQ_LIST,
    );
}

#[test]
fn bridge_enforces_admission_and_dispatches_recorded_cluster_routes() {
    let cfg = config_with_chart_root();
    let bridge = build_bridge(&cfg).unwrap();
    let cluster = RecordedLiveSmokeCluster::new();
    let state = state_for(cfg, &cluster);

    let unauth = K8sBridgeContext {
        caller: K8sCallerContext {
            authenticated: false,
            ..K8sCallerContext::read_only()
        },
        state: state.clone(),
    };
    assert!(bridge
        .dispatch(
            Envelope::new(hdr(ROUTE_K3S_STATUS), K8sPayload::K3sStatus),
            &unauth
        )
        .is_err());

    let ro = K8sBridgeContext {
        caller: K8sCallerContext::read_only(),
        state: state.clone(),
    };
    assert!(bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HOST_SERVICE_CONTROL),
                K8sPayload::ControlHostService {
                    service: HostService::Ci,
                    enabled: true
                }
            ),
            &ro
        )
        .is_err());

    let K8sResponse::K3sStatus(st) = bridge
        .dispatch(
            Envelope::new(hdr(ROUTE_K3S_STATUS), K8sPayload::K3sStatus),
            &ro,
        )
        .unwrap()
        .payload
    else {
        panic!("status")
    };
    assert!(st.k3s_available);
    let _ = bridge.dispatch(
        Envelope::new(hdr(ROUTE_K3S_RESOURCES), K8sPayload::K3sResources),
        &ro,
    );

    let mut sv = BTreeMap::new();
    sv.insert(
        "image.repository".into(),
        "ghcr.io/roachmaster/forge-hello".into(),
    );
    sv.insert("image.tag".into(), "v1".into());
    let K8sResponse::HelmTemplate(tpl) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_TEMPLATE),
                K8sPayload::HelmTemplate(HelmTemplateInput {
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello-service"),
                    namespace: "forge-hello".into(),
                    values_files: vec![],
                    set_values: sv.clone(),
                    set_string_values: BTreeMap::new(),
                }),
            ),
            &ro,
        )
        .unwrap()
        .payload
    else {
        panic!("template")
    };
    assert!(tpl.document_count > 0);

    let K8sResponse::HelmContractCheck(chk) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_CONTRACT_CHECK),
                K8sPayload::HelmContractCheck(HelmContractCheckInput {
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello-service"),
                    namespace: "forge-hello".into(),
                    values_files: vec![],
                    set_values: sv.clone(),
                    set_string_values: BTreeMap::new(),
                    require_network_policy: false,
                }),
            ),
            &ro,
        )
        .unwrap()
        .payload
    else {
        panic!("contract")
    };
    assert!(chk.document_count > 0);

    let mut mut_ctx = K8sBridgeContext {
        caller: K8sCallerContext::mutating_namespace("forge-hello"),
        state,
    };
    mut_ctx.caller.allow_ephemeral_smoke_namespace = true;
    mut_ctx
        .state
        .k3s
        .execute(forge_k8s::K3sRequest::KubectlCreateNamespace {
            namespace: "forge-hello".into(),
            dry_run_client: false,
        })
        .unwrap();
    assert!(bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_UPGRADE_INSTALL),
                K8sPayload::HelmUpgradeInstall(HelmUpgradeInstallInput {
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello-service"),
                    namespace: "forge-hello".into(),
                    values_files: vec![],
                    set_values: sv.clone(),
                    set_string_values: BTreeMap::new(),
                    dry_run: false,
                    atomic: false,
                    wait: true,
                    timeout_secs: 60,
                    create_namespace: true,
                })
            ),
            &ro
        )
        .is_err());

    let K8sResponse::HelmUpgradeInstall(_) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_UPGRADE_INSTALL),
                K8sPayload::HelmUpgradeInstall(HelmUpgradeInstallInput {
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello-service"),
                    namespace: "forge-hello".into(),
                    values_files: vec![],
                    set_values: sv.clone(),
                    set_string_values: BTreeMap::new(),
                    dry_run: false,
                    atomic: false,
                    wait: true,
                    timeout_secs: 60,
                    create_namespace: true,
                }),
            ),
            &mut_ctx,
        )
        .unwrap()
        .payload
    else {
        panic!("upgrade")
    };

    let K8sResponse::HelmStatus(_) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_STATUS),
                K8sPayload::HelmStatus(HelmStatusInput {
                    release: "forge-hello".into(),
                    namespace: "forge-hello".into(),
                }),
            ),
            &mut_ctx,
        )
        .unwrap()
        .payload
    else {
        panic!("helm status")
    };

    let K8sResponse::K3sServiceHealth(_) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_K3S_SERVICE_HEALTH),
                K8sPayload::K3sServiceHealth(HelmServiceHealthInput {
                    release: "forge-hello".into(),
                    namespace: "forge-hello".into(),
                    label_selector: None,
                }),
            ),
            &mut_ctx,
        )
        .unwrap()
        .payload
    else {
        panic!("health")
    };

    let K8sResponse::HelmUninstall(_) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HELM_UNINSTALL),
                K8sPayload::HelmUninstall(HelmUninstallInput {
                    release: "forge-hello".into(),
                    namespace: "forge-hello".into(),
                    ignore_not_found: true,
                    wait: true,
                    timeout_secs: 30,
                }),
            ),
            &mut_ctx,
        )
        .unwrap()
        .payload
    else {
        panic!("uninstall")
    };

    assert!(bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_REMOVE_FIXTURE),
                K8sPayload::RemoveFixture("forge-hello".into())
            ),
            &mut_ctx
        )
        .is_err());

    mut_ctx.caller.target_namespace = Some("forge-hello-smoke-1".into());
    let K8sResponse::K3sLiveSmoke(smoke) = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_K3S_LIVE_SMOKE),
                K8sPayload::K3sLiveSmoke(LiveK3sSmokeInput {
                    opt_in_live_cluster: true,
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello-service"),
                    namespace: "forge-hello-smoke-1".into(),
                    values_files: vec![],
                    set_values: sv,
                    set_string_values: BTreeMap::new(),
                    probe_host: "127.0.0.1".into(),
                    probe_port: 18080,
                    probe_timeout_ms: 5_000,
                    wait_timeout_secs: 120,
                    require_network_policy: false,
                    keep_namespace: false,
                    receipt_output_path: None,
                }),
            ),
            &mut_ctx,
        )
        .unwrap()
        .payload
    else {
        panic!("smoke")
    };
    assert!(smoke.cleanup_confirmed);
}
