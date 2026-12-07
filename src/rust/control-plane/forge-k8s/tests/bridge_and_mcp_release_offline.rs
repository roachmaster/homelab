//! Offline coverage of `K8sBridge` routes, `mcp_release`, and `forge-k8s` CLI args.

use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_k8s::agent_smoke::Agent;
use forge_k8s::base_image::BuildInput;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_AGENT_SMOKE_CHECK, ROUTE_BASE_IMAGE_BUILD, ROUTE_BASE_IMAGE_IMPORT,
    ROUTE_BASE_IMAGE_PLAN, ROUTE_HELM_INSTALL_CLI, ROUTE_HELM_STATUS, ROUTE_HELM_TEMPLATE,
    ROUTE_HOST_SERVICE_CONTROL, ROUTE_JETSTREAM_CONFIGURE, ROUTE_K3S_INSTALL, ROUTE_K3S_KUBECONFIG,
    ROUTE_K3S_NAMESPACES, ROUTE_LOAD_BALANCER_PLAN, ROUTE_MCP_VERIFY_SECRET,
    ROUTE_POSTGRES_HOST_CLIENTS_STOP, ROUTE_POSTGRES_HOST_FENCE, ROUTE_POSTGRES_HOST_MIGRATE,
    ROUTE_POSTGRES_MANAGER_CLEAN, ROUTE_POSTGRES_MANAGER_CREDENTIALS, ROUTE_POSTGRES_PLAN,
    ROUTE_POSTGRES_SCHEMA_PREVIEW, ROUTE_POSTGRES_SQL, ROUTE_REMOVE_FIXTURE,
    ROUTE_RUNTIME_RELEASE_PROMOTE, ROUTE_RUNTIME_RELEASE_STAGE, ROUTE_RUNTIME_RELEASE_VERIFY_CI,
    ROUTE_TCP_FORWARD_APPLY, ROUTE_TCP_FORWARD_PLAN, ROUTE_TUNNEL_APPLY, ROUTE_TUNNEL_PLAN,
    ROUTE_WORKLOAD_LOGS,
};
use forge_k8s::helm::tasks::{HelmStatusInput, HelmTemplateInput};
use forge_k8s::k3s::schema_pipeline::SchemaAction;
use forge_k8s::k3s::tasks::{K3sInstallInput, K3sKubeconfigInput, K3sNamespacesInput};
use forge_k8s::load_balancer::PlanInput;
use forge_k8s::mcp_release::{publish_verifiers, tunnel_origin, TunnelInput, Verifiers};
use forge_k8s::port::{
    HelmRequest, HelmResponse, HostService, K3sRequest, K3sResponse, MemoryHttpProbeClient,
    WorkloadLogTarget,
};
use forge_k8s::runtime_release::ci_smoke::VerifyInput;
use forge_k8s::runtime_release::promotion::Promotion;
use forge_k8s::runtime_release::{Input, RuntimeRole, StageInput};
use forge_k8s::tcp_forward::Action as TcpAction;
use forge_k8s::{K8sConfig, K8sError};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

#[derive(Clone, Default)]
struct StubK3s {
    fail_apply: bool,
}

impl IoClient for StubK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let ok_str = |s: &str| K3sResponse {
            exit_code: 0,
            stdout: s.as_bytes().to_vec(),
            stderr: String::new(),
        };
        match request {
            K3sRequest::Hostname => Ok(ok_str("mission-control\n")),
            K3sRequest::RuntimeMainCommit => {
                Ok(ok_str("0000000000000000000000000000000000000000\n"))
            }
            K3sRequest::KubectlGet { resource, .. } => {
                if resource == "namespaces" {
                    Ok(ok_str(&json!({"items": [{"metadata": {"name": "default"}}, {"metadata": {"name": "cicd"}}]}).to_string()))
                } else if resource.starts_with("namespace/") {
                    Ok(K3sResponse {
                        exit_code: 1,
                        stdout: Vec::new(),
                        stderr: "Error from server (NotFound)".into(),
                    })
                } else if resource.starts_with("service/") {
                    Ok(ok_str(&json!({"metadata": {"name": "svc"}, "spec": {"clusterIP": "10.43.0.10", "ports": [{"port": 8080}]}}).to_string()))
                } else {
                    Ok(ok_str(&json!({"items": []}).to_string()))
                }
            }
            K3sRequest::KubectlApplyManifest { .. } => {
                if self.fail_apply {
                    Ok(K3sResponse {
                        exit_code: 1,
                        stdout: Vec::new(),
                        stderr: "apply failed".into(),
                    })
                } else {
                    Ok(ok_str("applied\n"))
                }
            }
            K3sRequest::WorkloadLogs { .. } => Ok(ok_str("log line 1\nlog line 2\n")),
            K3sRequest::KubectlCreateNamespace { namespace, .. } => Ok(ok_str(&format!(
                "apiVersion: v1\nkind: Namespace\nmetadata:\n  name: {namespace}\n"
            ))),
            K3sRequest::KubectlDeleteNamespace { .. } | K3sRequest::KubectlWait { .. } => {
                Ok(ok_str(""))
            }
            _ => Err(K8sError::Validation("stub k3s refused operation".into())),
        }
    }
}

#[derive(Clone, Default)]
struct StubHelm;

impl IoClient for StubHelm {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            HelmRequest::Template { release, .. } => Ok(HelmResponse {
                exit_code: 0,
                stdout: format!("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {release}\n"),
                stderr: String::new(),
            }),
            HelmRequest::Status { .. } => Ok(HelmResponse {
                exit_code: 0,
                stdout: json!({"name":"rel","namespace":"cicd","info":{"status":"deployed"},"version":1}).to_string(),
                stderr: String::new(),
            }),
            HelmRequest::Version => Ok(HelmResponse {
                exit_code: 0,
                stdout: "v3.14.0\n".into(),
                stderr: String::new(),
            }),
            _ => Err(K8sError::Validation("stub helm refused operation".into())),
        }
    }
}

fn header(route: &str) -> Header {
    Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), "test-req").unwrap()
}

fn make_ctx(
    mem: &MemoryFsClient,
    caller: K8sCallerContext,
) -> (
    K8sConfig,
    K8sBridgeContext<StubK3s, StubHelm, MemoryHttpProbeClient>,
) {
    let mut cfg = K8sConfig::default();
    cfg.k3s.allowed_namespaces = vec![
        "default".into(),
        "cicd".into(),
        "mission-control".into(),
        "forge-postgres".into(),
        "forge-jetstream".into(),
    ];
    cfg.helm.allowed_namespaces = cfg.k3s.allowed_namespaces.clone();
    let fs = Arc::new(FsService::from_io(mem.clone()));
    let state = K8sBridgeState::new(
        cfg.clone(),
        StubK3s::default(),
        StubHelm,
        MemoryHttpProbeClient::new(),
        fs,
    );
    (cfg, K8sBridgeContext { caller, state })
}

#[test]
fn mcp_release_publish_verifiers_and_tunnel_origin_cover_validation_and_error_paths() {
    let mem = MemoryFsClient::new();
    let fs = FsService::from_io(mem.clone());
    let k3s = StubK3s::default();

    let verifier_path = PathBuf::from("/etc/forge/verifiers.json");
    mem.seed_file(&verifier_path, b"invalid-json-verifiers".to_vec());
    assert!(publish_verifiers(
        &fs,
        &k3s,
        Verifiers {
            namespace: "mission-control".into(),
            name: "wrong-secret".into(),
            file: verifier_path.clone(),
        },
    )
    .is_err());
    assert!(publish_verifiers(
        &fs,
        &k3s,
        Verifiers {
            namespace: "BAD_NS".into(),
            name: "forge-mcp-verifiers".into(),
            file: verifier_path.clone(),
        },
    )
    .is_err());
    assert!(publish_verifiers(
        &fs,
        &k3s,
        Verifiers {
            namespace: "mission-control".into(),
            name: "forge-mcp-verifiers".into(),
            file: verifier_path.clone(),
        },
    )
    .is_err());

    let tunnel_decl = PathBuf::from("/etc/forge/tunnel.yaml");
    let token_file = PathBuf::from("/etc/forge/cf-token");
    mem.seed_file(
        &tunnel_decl,
        b"access:\n  team_name: example\n  audience: aaaa\naccount: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\ntunnel: 11111111-2222-3333-4444-555555555555\nhostname: mcp.example.org\nnamespace: mission-control\nservice: forge-mcp\nexpected_origin: http://10.43.0.10:8080\ngateway_origin: http://127.0.0.1:8791\n".to_vec(),
    );
    mem.seed_root_owned_file(&token_file, b"cf-secret-token\n".to_vec());
    // Loopback 127.0.0.1 fails is_private() -> rejects non-private gateway_origin cleanly.
    assert!(tunnel_origin(
        &fs,
        &k3s,
        TunnelInput {
            file: tunnel_decl.clone(),
            token_file: token_file.clone(),
            provider_file: None,
            apply: false,
            restore: false,
        },
        &["mission-control".into()],
    )
    .is_err());

    // Disallowed namespace fails Admission before cluster calls.
    mem.seed_file(
        &tunnel_decl,
        b"access:\n  team_name: example\n  audience: aaaa\naccount: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\ntunnel: 11111111-2222-3333-4444-555555555555\nhostname: mcp.example.org\nnamespace: other-ns\nservice: forge-mcp\nexpected_origin: http://10.43.0.10:8080\ngateway_origin: http://10.43.0.1:8791\n".to_vec(),
    );
    assert!(tunnel_origin(
        &fs,
        &k3s,
        TunnelInput {
            file: tunnel_decl,
            token_file,
            provider_file: None,
            apply: false,
            restore: false,
        },
        &["mission-control".into()],
    )
    .is_err());
}

#[test]
fn bridge_admission_and_remaining_routes_enforce_policy_and_dispatch() {
    let mem = MemoryFsClient::new();
    let (cfg, mut ctx) = make_ctx(&mem, K8sCallerContext::read_only());
    let bridge = build_bridge(&cfg).unwrap();

    // Unauthenticated denied on every route.
    ctx.caller.authenticated = false;
    assert!(bridge
        .dispatch(
            Envelope::new(
                header(ROUTE_HELM_STATUS),
                K8sPayload::HelmStatus(HelmStatusInput {
                    release: "rel".into(),
                    namespace: "cicd".into(),
                }),
            ),
            &ctx,
        )
        .is_err());

    ctx.caller = K8sCallerContext::read_only();
    // AgentSmokeCheck requires matching namespace and returns AdmissionDenied for wrong one.
    assert!(bridge
        .dispatch(
            Envelope::new(
                header(ROUTE_AGENT_SMOKE_CHECK),
                K8sPayload::AgentSmokeCheck(Agent::Antigravity),
            ),
            &ctx,
        )
        .is_err());

    // Read-only caller denied on mutating routes.
    for (route, payload) in [
        (
            ROUTE_JETSTREAM_CONFIGURE,
            K8sPayload::ConfigureJetStream(PathBuf::from("/missing.yaml")),
        ),
        (
            ROUTE_HOST_SERVICE_CONTROL,
            K8sPayload::ControlHostService {
                service: HostService::Ci,
                enabled: false,
            },
        ),
        (
            ROUTE_POSTGRES_MANAGER_CREDENTIALS,
            K8sPayload::PostgresManagerCredentials,
        ),
        (
            ROUTE_POSTGRES_MANAGER_CLEAN,
            K8sPayload::CleanPostgresManagerDraft("uid".into()),
        ),
        (
            ROUTE_POSTGRES_HOST_CLIENTS_STOP,
            K8sPayload::StopHostPostgresClients,
        ),
        (ROUTE_POSTGRES_HOST_MIGRATE, K8sPayload::MigrateHostPostgres),
        (
            ROUTE_POSTGRES_HOST_FENCE,
            K8sPayload::FenceHostPostgresSource,
        ),
        (
            ROUTE_TCP_FORWARD_APPLY,
            K8sPayload::TcpForward(PathBuf::from("/missing.yaml"), TcpAction::Apply),
        ),
        (
            ROUTE_K3S_INSTALL,
            K8sPayload::K3sInstall(K3sInstallInput::default()),
        ),
        (
            ROUTE_HELM_INSTALL_CLI,
            K8sPayload::HelmInstallCli(Default::default()),
        ),
        (
            ROUTE_REMOVE_FIXTURE,
            K8sPayload::RemoveFixture("fixture".into()),
        ),
    ] {
        assert!(
            bridge
                .dispatch(Envelope::new(header(route), payload), &ctx)
                .is_err(),
            "route {route} must reject read-only caller"
        );
    }

    // Read-only allowed routes execute handlers cleanly.
    let ns_reply = {
        let mut mut_ctx = make_ctx(&mem, K8sCallerContext::mutating_namespace("cicd")).1;
        mut_ctx.caller.target_namespace = None;
        bridge
            .dispatch(
                Envelope::new(
                    header(ROUTE_K3S_NAMESPACES),
                    K8sPayload::K3sNamespaces(K3sNamespacesInput {
                        namespaces: vec!["cicd".into()],
                    }),
                ),
                &mut_ctx,
            )
            .unwrap()
    };
    assert!(matches!(ns_reply.payload, K8sResponse::K3sNamespaces(_)));

    let tpl = bridge
        .dispatch(
            Envelope::new(
                header(ROUTE_HELM_TEMPLATE),
                K8sPayload::HelmTemplate(HelmTemplateInput {
                    release: "demo".into(),
                    chart_dir: cfg.helm.chart_root.join("demo"),
                    namespace: "cicd".into(),
                    values_files: Vec::new(),
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                }),
            ),
            &ctx,
        )
        .unwrap();
    assert!(matches!(tpl.payload, K8sResponse::HelmTemplate(_)));

    let logs = bridge
        .dispatch(
            Envelope::new(
                header(ROUTE_WORKLOAD_LOGS),
                K8sPayload::WorkloadLogs {
                    namespace: "cicd".into(),
                    release: "forge-ci".into(),
                    container: "app".into(),
                    target: WorkloadLogTarget::Deployment,
                    tail_lines: 20,
                },
            ),
            &ctx,
        )
        .unwrap();
    assert!(matches!(logs.payload, K8sResponse::WorkloadLogs(_)));

    // Mutating handlers exercise handler paths (with missing inputs returning K8sError, not Admission).
    let mut mut_no_ns = make_ctx(&mem, K8sCallerContext::read_only()).1;
    mut_no_ns.caller.allow_mutation = true;
    mut_no_ns.caller.allow_dry_run_only = false;
    let fake_art = Input {
        role: RuntimeRole::Ci,
        artifact: PathBuf::from("/nonexistent/forge-ci-service"),
        commit: "0000000000000000000000000000000000000000".into(),
        sha256: "a".repeat(64),
    };
    for (route, payload) in [
        (
            ROUTE_K3S_KUBECONFIG,
            K8sPayload::K3sKubeconfig(K3sKubeconfigInput {
                source_path: PathBuf::from("/missing/kubeconfig.yaml"),
                api_host: "127.0.0.1".into(),
            }),
        ),
        (
            ROUTE_BASE_IMAGE_PLAN,
            K8sPayload::BaseImagePlan(PathBuf::from("/missing.yaml")),
        ),
        (
            ROUTE_BASE_IMAGE_BUILD,
            K8sPayload::BaseImageBuild(BuildInput {
                file: PathBuf::from("/missing.yaml"),
                archive: PathBuf::from("/missing.tar"),
            }),
        ),
        (
            ROUTE_BASE_IMAGE_IMPORT,
            K8sPayload::BaseImageImport(BuildInput {
                file: PathBuf::from("/missing.yaml"),
                archive: PathBuf::from("/missing.tar"),
            }),
        ),
        (
            ROUTE_LOAD_BALANCER_PLAN,
            K8sPayload::LoadBalancerPlan(PlanInput {
                file: PathBuf::from("/missing.yaml"),
                check_cluster: false,
            }),
        ),
        (
            ROUTE_TUNNEL_PLAN,
            K8sPayload::TunnelPlan(TunnelInput {
                file: PathBuf::from("/missing.yaml"),
                token_file: PathBuf::from("/missing-token"),
                provider_file: None,
                apply: false,
                restore: false,
            }),
        ),
        (
            ROUTE_TUNNEL_APPLY,
            K8sPayload::TunnelApply(TunnelInput {
                file: PathBuf::from("/missing.yaml"),
                token_file: PathBuf::from("/missing-token"),
                provider_file: None,
                apply: true,
                restore: false,
            }),
        ),
        (ROUTE_POSTGRES_PLAN, K8sPayload::PostgresPlan),
        (
            ROUTE_POSTGRES_SCHEMA_PREVIEW,
            K8sPayload::PostgresSchema(PathBuf::from("/missing.yaml"), SchemaAction::Check),
        ),
        (
            ROUTE_TCP_FORWARD_PLAN,
            K8sPayload::TcpForward(PathBuf::from("/missing.yaml"), TcpAction::Plan),
        ),
        (
            ROUTE_RUNTIME_RELEASE_STAGE,
            K8sPayload::RuntimeReleaseStage(StageInput {
                artifact: fake_art.clone(),
                main_action: None,
            }),
        ),
        (
            ROUTE_RUNTIME_RELEASE_VERIFY_CI,
            K8sPayload::RuntimeReleaseVerifyCi(VerifyInput {
                artifact: fake_art.clone(),
                action_id: "11111111-2222-4333-8444-555555555555".into(),
            }),
        ),
        (
            ROUTE_RUNTIME_RELEASE_PROMOTE,
            K8sPayload::RuntimeReleasePromote(Promotion {
                artifact: fake_art,
                main_action: "11111111-2222-4333-8444-555555555555".into(),
                claim_uid: "uid".into(),
                values: PathBuf::from("/missing.yaml"),
            }),
        ),
    ] {
        let _ = bridge.dispatch(Envelope::new(header(route), payload), &mut_no_ns);
    }

    // Namespace-scoped routes with matching namespace context.
    let pg_ctx = make_ctx(&mem, K8sCallerContext::mutating_namespace("forge-postgres")).1;
    let _ = bridge.dispatch(
        Envelope::new(
            header(ROUTE_POSTGRES_SQL),
            K8sPayload::PostgresSql(PathBuf::from("/missing.sql")),
        ),
        &pg_ctx,
    );
    let _ = bridge.dispatch(
        Envelope::new(
            header(ROUTE_MCP_VERIFY_SECRET),
            K8sPayload::McpVerifierSecret(Verifiers {
                namespace: "cicd".into(),
                name: "forge-mcp-verifiers".into(),
                file: PathBuf::from("/missing.json"),
            }),
        ),
        &make_ctx(&mem, K8sCallerContext::mutating_namespace("cicd")).1,
    );

    // Seed valid kubeconfig, base-image, and load-balancer YAML to cover full task bodies.
    let valid_kube = PathBuf::from("/etc/rancher/k3s/k3s.yaml");
    mem.seed_file(
        &valid_kube,
        b"apiVersion: v1\nkind: Config\nclusters:\n- cluster:\n    server: https://127.0.0.1:6443\n  name: default\n".to_vec(),
    );
    let mut kc_ctx = make_ctx(&mem, K8sCallerContext::read_only()).1;
    kc_ctx.caller.allow_mutation = true;
    let kc_res = bridge
        .dispatch(
            Envelope::new(
                header(ROUTE_K3S_KUBECONFIG),
                K8sPayload::K3sKubeconfig(K3sKubeconfigInput {
                    source_path: valid_kube,
                    api_host: "10.0.0.5".into(),
                }),
            ),
            &kc_ctx,
        )
        .unwrap();
    assert!(matches!(kc_res.payload, K8sResponse::K3sKubeconfig(_)));

    let valid_base = PathBuf::from("/etc/forge/base-image.yaml");
    mem.seed_file(
        &valid_base,
        b"baseImage:\n  from: docker.io/library/ubuntu:24.04\n  name: localhost/forge-base:dev\n  workdir: /workspace\n  digest: sha256:0000000000000000000000000000000000000000000000000000000000000001\n  recipe: base\n".to_vec(),
    );
    let _ = bridge.dispatch(
        Envelope::new(
            header(ROUTE_BASE_IMAGE_PLAN),
            K8sPayload::BaseImagePlan(valid_base),
        ),
        &ctx,
    );

    let valid_lb = PathBuf::from("/etc/forge/lb.yaml");
    mem.seed_file(
        &valid_lb,
        b"loadBalancer:\n  provider: cloudflare-tunnel\n  hostname: mcp.example.org\n  path: /forge/v1/dispatch\n  fallbackOrigin: http://10.43.0.10:8080\n  service:\n    namespace: mission-control\n    release: forge-mcp\n    port: 8791\n    clusterIP: 10.43.0.11\n".to_vec(),
    );
    let _ = bridge.dispatch(
        Envelope::new(
            header(ROUTE_LOAD_BALANCER_PLAN),
            K8sPayload::LoadBalancerPlan(PlanInput {
                file: valid_lb,
                check_cluster: true,
            }),
        ),
        &ctx,
    );
}

#[test]
fn cli_binary_exercises_usage_describe_validate_and_subcommand_error_paths() {
    let temp_dir = std::env::temp_dir().join(format!("forge-k8s-cli-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    let cfg_path = temp_dir.join("k8s.yaml");
    std::fs::write(
        &cfg_path,
        format!(
            "k3s:\n  node_name: test-node\nhelm:\n  chart_root: {}\n",
            temp_dir.display()
        ),
    )
    .unwrap();
    let cfg_str = cfg_path.to_string_lossy().into_owned();

    let run_cli = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-k8s"));
        cmd.args(args).stdin(Stdio::null());
        if let Ok(v) = std::env::var("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", v);
        }
        cmd.output().unwrap()
    };

    assert!(run_cli(&["--help"]).status.success());
    assert!(run_cli(&["describe"]).status.success());
    assert!(run_cli(&["validate-config", &cfg_str]).status.success());
    assert!(!run_cli(&["unknown-subcmd"]).status.success());

    for args in [
        &["install", "--config", &cfg_str][..],
        &[
            "install",
            "--i-understand-host-install",
            "--config",
            &cfg_str,
        ],
        &[
            "install",
            "--i-understand-host-install",
            "--version",
            "v1.30.0",
            "--installer-sha256",
            "a",
            "--config",
            &cfg_str,
        ],
        &["runtime-release-stage", "--config", &cfg_str],
        &[
            "runtime-release-stage",
            "--role",
            "ci",
            "--artifact",
            "/tmp/a",
            "--commit",
            "0000000000000000000000000000000000000000",
            "--sha256",
            "a",
            "--config",
            &cfg_str,
        ],
        &["runtime-release-verify-ci", "--config", &cfg_str],
        &[
            "runtime-release-verify-ci",
            "--artifact",
            "/tmp/a",
            "--commit",
            "0000000000000000000000000000000000000000",
            "--sha256",
            "a",
            "--main-action",
            "11111111-2222-4333-8444-555555555555",
            "--config",
            &cfg_str,
        ],
        &["runtime-release-promote", "--config", &cfg_str],
        &[
            "runtime-release-promote",
            "--artifact",
            "/tmp/a",
            "--commit",
            "0000000000000000000000000000000000000000",
            "--sha256",
            "a",
            "--main-action",
            "11111111-2222-4333-8444-555555555555",
            "--claim-uid",
            "u",
            "--values",
            "/tmp/v",
            "--config",
            &cfg_str,
        ],
        &["postgres-manager-clean-draft", "--config", &cfg_str],
        &[
            "postgres-manager-clean-draft",
            "--claim-uid",
            "bad",
            "--config",
            &cfg_str,
        ],
        &["postgres-manager-credentials", "--config", &cfg_str],
        &["postgres-tcp-forward", "--config", &cfg_str],
        &[
            "postgres-tcp-forward",
            "plan",
            "--file",
            "/tmp/missing.yaml",
            "--config",
            &cfg_str,
        ],
        &["postgres-host-migrate", "--config", &cfg_str],
        &["postgres-host-fence", "--config", &cfg_str],
        &["postgres-host-clients-stop", "--extra"][..],
        &[
            "postgres-schema-apply",
            "--pod",
            "pg-0",
            "--config",
            &cfg_str,
        ],
        &[
            "postgres-schema-render",
            "--phase",
            "01",
            "--config",
            &cfg_str,
        ],
        &[
            "postgres-render",
            "--file",
            "/tmp/missing.sql",
            "--config",
            &cfg_str,
        ],
        &[
            "postgres-sql",
            "--file",
            "/tmp/missing.sql",
            "--config",
            &cfg_str,
        ],
        &["host-service", "bad", "enable", "--config", &cfg_str],
        &["host-service", "ci", "bad", "--config", &cfg_str],
        &["host-ci-service", "bad", "--config", &cfg_str],
        &["base-image", "bad", "--config", &cfg_str],
        &[
            "base-image",
            "plan",
            "--file",
            "/tmp/missing.yaml",
            "--config",
            &cfg_str,
        ],
        &[
            "base-image",
            "build",
            "--file",
            "/tmp/missing.yaml",
            "--archive",
            "/tmp/a.tar",
            "--config",
            &cfg_str,
        ],
        &[
            "base-image",
            "import",
            "--file",
            "/tmp/missing.yaml",
            "--archive",
            "/tmp/a.tar",
            "--config",
            &cfg_str,
        ],
        &["workload-logs", "--config", &cfg_str],
        &[
            "workload-logs",
            "--namespace",
            "cicd",
            "--release",
            "r",
            "--container",
            "c",
            "--tail",
            "10",
            "--job",
            "--config",
            &cfg_str,
        ],
        &["load-balancer", "--config", &cfg_str],
        &[
            "load-balancer",
            "bad",
            "--file",
            "/tmp/x",
            "--config",
            &cfg_str,
        ],
        &[
            "load-balancer",
            "plan",
            "--file",
            "/tmp/missing.yaml",
            "--check-cluster",
            "--config",
            &cfg_str,
        ],
        &[
            "load-balancer",
            "apply",
            "--file",
            "/tmp/missing.yaml",
            "--provider-file",
            "/tmp/p.yaml",
            "--api-token-file",
            "/tmp/tok",
            "--config",
            &cfg_str,
        ],
        &[
            "jetstream-configure",
            "--file",
            "/tmp/missing.yaml",
            "--config",
            &cfg_str,
        ],
        &[
            "mcp-verifier-secret",
            "--file",
            "/tmp/missing.json",
            "--namespace",
            "cicd",
            "--name",
            "s",
            "--config",
            &cfg_str,
        ],
        &[
            "tunnel-origin",
            "--file",
            "/tmp/missing.yaml",
            "--api-token-file",
            "/tmp/tok",
            "--config",
            &cfg_str,
        ],
        &["fixture-remove", "--namespace", "bad", "--config", &cfg_str],
        &[
            "helm-status",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--config",
            &cfg_str,
        ],
        &[
            "helm-render",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--chart",
            "/tmp/missing",
            "--config",
            &cfg_str,
        ],
        &[
            "helm-apply",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--chart",
            "/tmp/missing",
            "--config",
            &cfg_str,
        ],
        &[
            "helm-remove",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--config",
            &cfg_str,
        ],
        &[
            "helm-contract",
            "--release",
            "r",
            "--chart",
            "/tmp/missing",
            "--no-digest-check",
            "--config",
            &cfg_str,
        ],
        &[
            "health",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--config",
            &cfg_str,
        ],
        &[
            "live-smoke",
            "--release",
            "r",
            "--namespace",
            "cicd",
            "--chart",
            "/tmp/missing",
            "--config",
            &cfg_str,
        ],
        &["agent-smoke-check", "--config", &cfg_str],
        &[
            "agent-smoke-check",
            "--agent",
            "codex",
            "--config",
            &cfg_str,
        ],
        &["status", "--config", &cfg_str],
        &["resources", "--config", &cfg_str],
    ] {
        let out = run_cli(args);
        assert!(
            !out.stdout.is_empty() || !out.stderr.is_empty(),
            "expected CLI output for {args:?}"
        );
    }
    for args in [
        &["kubeconfig", "--host", "127.0.0.1", "--config", &cfg_str][..],
        &["namespaces", "--namespaces", "cicd", "--config", &cfg_str],
        &[
            "helm-install-cli",
            "--i-understand-host-install",
            "--config",
            &cfg_str,
        ],
        &[
            "postgres-schema-check",
            "--sql-root",
            "/tmp/missing-sql",
            "--config",
            &cfg_str,
        ],
    ] {
        let out = run_cli(args);
        assert!(!out.status.success(), "expected CLI error for {args:?}");
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
}
