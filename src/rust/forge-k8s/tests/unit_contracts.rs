//! Tier 1 unit tests (run in `make ci`): validation, argv assembly, parsers,
//! DescribeCommand metadata, PreparedGroup freeze checks, example config, and Bridge admission.

use forge_clients::boot::{CoreMode, FacadeConfig, FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessOps, ProcessService, StdinPolicy, TimeoutPolicy};
use forge_clients::register as register_clients;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::bridge::DispatchError;
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::Factory;
use forge_k8s::assembly::register as register_k8s;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, CONTRACT_VERSION,
    ROUTE_HELM_STATUS, ROUTE_HELM_TEMPLATE, ROUTE_HELM_UPGRADE_INSTALL, ROUTE_K3S_LIVE_SMOKE,
    ROUTE_K3S_NAMESPACES, ROUTE_K3S_STATUS,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::describe::K8sCommandCatalog;
use forge_k8s::error::K8sError;
use forge_k8s::helm::args::build_helm_process_request;
use forge_k8s::helm::parse::{parse_helm_status_json, parse_rendered_documents};
use forge_k8s::helm::tasks::HelmUpgradeInstallInput;
use forge_k8s::k3s::args::build_k3s_process_request;

use forge_k8s::k3s::parse::{
    parse_deployments_json, parse_namespaces_json, parse_nodes_json, parse_pods_json,
    parse_service_contracts_json, parse_services_and_endpoints_json, rewrite_kubeconfig_host,
};
use forge_k8s::k3s::tasks::K3sNamespacesInput;
use forge_k8s::port::{
    CliHelmClient, CliK3sClient, HelmRequest, K3sRequest, KubectlOutput, MemoryHttpProbeClient,
    WorkloadLogTarget,
};
use forge_k8s::validation::{
    validate_api_host, validate_chart_path, validate_dns_label, validate_https_url,
    validate_label_selector, validate_pinned_image_digest, validate_safe_token, validate_set_pair,
};
use forge_k8s::verify::smoke::LiveK3sSmokeInput;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn workload_logs_selects_a_job_or_deployment_without_shell_arguments() {
    for (target, resource, tail_lines, tail_arg) in [
        (
            WorkloadLogTarget::Deployment,
            "deployment/coverage-run",
            100,
            "--tail=100",
        ),
        (
            WorkloadLogTarget::Job,
            "job/coverage-run",
            4096,
            "--tail=4096",
        ),
    ] {
        let request = build_k3s_process_request(
            &K8sConfig::default().k3s,
            &K3sRequest::WorkloadLogs {
                namespace: "cicd".into(),
                release: "coverage-run".into(),
                container: "report".into(),
                target,
                tail_lines,
            },
        )
        .unwrap();
        assert!(request.argv.ends_with(
            &[
                "logs",
                resource,
                "--namespace",
                "cicd",
                "--container",
                "report",
                tail_arg
            ]
            .map(str::to_owned)
        ));
    }
}

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    std::fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn validators_enforce_dns_paths_flags_and_immutable_digests() {
    assert!(validate_dns_label("namespace", "mission-control").is_ok());
    assert!(validate_dns_label("namespace", "-flag").is_err());
    assert!(validate_dns_label("namespace", "Upper").is_err());
    assert!(validate_dns_label("namespace", "bad/slash").is_err());
    assert!(validate_dns_label("namespace", "").is_err());

    assert!(validate_safe_token("service", "k3s").is_ok());
    assert!(validate_safe_token("service", "--all").is_err());
    assert!(validate_safe_token("service", "k3s;rm").is_ok());
    assert!(validate_safe_token("service", "k3s rm").is_err());

    assert!(validate_label_selector("app.kubernetes.io/instance=forge-hello").is_ok());
    assert!(validate_label_selector("-flag").is_err());
    assert!(validate_label_selector("bad;cmd").is_err());

    assert!(validate_api_host("192.168.4.142").is_ok());
    assert!(validate_api_host("mission-control.local").is_ok());
    assert!(validate_api_host("http://192.168.4.142").is_err());

    assert!(validate_chart_path(
        &PathBuf::from("src/resources/deploy/k8s/charts"),
        &PathBuf::from("forge-hello")
    )
    .is_ok());
    assert!(validate_chart_path(
        &PathBuf::from("src/resources/deploy/k8s/charts"),
        &PathBuf::from("../secrets")
    )
    .is_err());
    assert!(validate_chart_path(
        &PathBuf::from("src/resources/deploy/k8s/charts"),
        &PathBuf::from("/etc/passwd")
    )
    .is_err());

    assert!(validate_set_pair("release.id", "rel-123").is_ok());
    assert!(validate_set_pair("--bad", "x").is_err());
    assert!(validate_set_pair("a=b", "x").is_err());
    assert!(validate_set_pair("k", "bad\nline").is_err());

    assert!(validate_pinned_image_digest(
        "ghcr.io/homelab-forge/forge-hello-service@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    )
    .is_ok());
    assert!(
        validate_pinned_image_digest("ghcr.io/homelab-forge/forge-hello-service:latest").is_err()
    );
    assert!(
        validate_pinned_image_digest("ghcr.io/homelab-forge/forge-hello-service:v1.0.0").is_err()
    );

    assert!(validate_https_url("url", "https://get.k3s.io").is_ok());
    assert!(validate_https_url("url", "http://get.k3s.io").is_err());
}

#[test]
fn argv_builders_emit_explicit_bounded_commands_without_shells() {
    let cfg = K8sConfig::default();

    let apply = build_k3s_process_request(
        &cfg.k3s,
        &K3sRequest::KubectlApplyManifest {
            manifest_yaml: "apiVersion: v1\nkind: Namespace\n".into(),
        },
    )
    .unwrap();
    assert_eq!(apply.argv[0], "kubectl");
    assert!(!apply.argv.iter().any(|a| a == "sh" || a == "bash"));
    assert_eq!(
        apply.timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(cfg.k3s.command_timeout_secs))
    );
    assert!(matches!(apply.stdin, StdinPolicy::Bytes(_)));

    let get_nodes = build_k3s_process_request(
        &cfg.k3s,
        &K3sRequest::KubectlGet {
            resource: "nodes".into(),
            namespace: None,
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        },
    )
    .unwrap();
    assert_eq!(
        get_nodes.argv,
        vec![
            "kubectl",
            "--kubeconfig",
            "/etc/rancher/k3s/k3s.yaml",
            "--request-timeout=10s",
            "get",
            "nodes",
            "-o",
            "json"
        ]
    );

    let helm_up = build_helm_process_request(
        &cfg.helm,
        &HelmRequest::UpgradeInstall {
            release: "forge-hello".into(),
            chart_dir: PathBuf::from("forge-hello"),
            namespace: "mission-control".into(),
            values_files: vec![],
            set_values: BTreeMap::from([("replicaCount".into(), "1".into())]),
            set_string_values: BTreeMap::from([("release.id".into(), "rel-1".into())]),
            dry_run: true,
            atomic: false,
            wait: true,
            timeout_secs: 60,
            create_namespace: false,
        },
    )
    .unwrap();
    assert_eq!(helm_up.argv[0], "helm");
    assert!(helm_up.argv.contains(&"--dry-run=server".to_string()));
    assert!(helm_up.argv.contains(&"--hide-secret".to_string()));
    assert!(helm_up.argv.contains(&"--set".to_string()));
    assert!(helm_up.argv.contains(&"--set-string".to_string()));
    assert!(helm_up
        .argv
        .contains(&"src/resources/deploy/k8s/charts/forge-hello".to_string()));
}

#[test]
fn output_parsers_extract_structured_cluster_and_helm_state() {
    let nodes = parse_nodes_json(
        r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#,
    )
    .unwrap();
    assert_eq!(nodes.len(), 1);
    assert!(nodes[0].ready);

    let namespaces = parse_namespaces_json(
        r#"{"items":[{"metadata":{"name":"queue"}},{"metadata":{"name":"mission-control"}}]}"#,
    )
    .unwrap();
    assert_eq!(namespaces, vec!["mission-control", "queue"]);

    let deps = parse_deployments_json(
        r#"{"items":[{"metadata":{"name":"forge-hello","generation":2},"spec":{"replicas":1},"status":{"observedGeneration":2,"availableReplicas":1,"updatedReplicas":1}}]}"#,
    )
    .unwrap();
    assert!(deps[0].healthy);

    let pods = parse_pods_json(
        r#"{"items":[{"metadata":{"name":"forge-hello-abc"},"status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":0}]}}]}"#,
    )
    .unwrap();
    assert!(pods[0].healthy);

    let svcs = parse_services_and_endpoints_json(
        r#"{"items":[{"metadata":{"name":"forge-hello"},"spec":{"type":"ClusterIP","clusterIP":"10.43.0.10","ports":[{"port":80}]}}]}"#,
        r#"{"items":[{"metadata":{"name":"forge-hello"},"subsets":[{"addresses":[{"ip":"10.42.0.9"}]}]}]}"#,
    )
    .unwrap();
    assert_eq!(svcs[0].ready_endpoints, vec!["10.42.0.9"]);

    let cms = parse_service_contracts_json(
        r#"{"items":[{"metadata":{"name":"forge-hello-service-contract","labels":{"forge.mission-control/contract":"service"},"annotations":{"forge.mission-control/contract-version":"forge-hello-service/v1"}},"data":{"contract.yaml":"schema_version: forge-hello-service/v1"}}]}"#,
    )
    .unwrap();
    assert_eq!(cms.len(), 1);
    assert_eq!(
        cms[0].contract_version.as_deref(),
        Some("forge-hello-service/v1")
    );

    let h = parse_helm_status_json(
        r#"{"name":"forge-hello","namespace":"mission-control","version":1,"info":{"status":"deployed"},"chart":{"metadata":{"name":"forge-hello","version":"0.1.0","appVersion":"0.1.0"}}}"#,
    )
    .unwrap();
    assert_eq!(h.status, "deployed");
    assert_eq!(h.revision, 1);

    let docs = parse_rendered_documents("kind: ServiceAccount\n---\nkind: Deployment\n").unwrap();
    assert_eq!(docs.len(), 2);

    let rewritten =
        rewrite_kubeconfig_host("server: https://127.0.0.1:6443\n", "192.168.4.142").unwrap();
    assert_eq!(rewritten, "server: https://192.168.4.142:6443\n");
}

#[test]
fn describe_catalog_validates_cleanly_without_io() {
    let catalog = K8sCommandCatalog;
    assert!(validate_descriptors(catalog.descriptors()).is_ok());
    let names: Vec<&str> = catalog.descriptors().iter().map(|d| d.name).collect();
    assert!(names.contains(&"k3s.status"));
    assert!(names.contains(&"k3s.install"));
    assert!(names.contains(&"helm.upgrade_install"));
    assert!(names.contains(&"helm.contract_check"));
    assert!(names.contains(&"k3s.live_smoke"));
}

#[test]
fn sanitized_example_yaml_loads_and_validates_through_crate_validator() {
    let raw =
        std::fs::read_to_string(repo_root().join("src/resources/deploy/k8s/examples/k8s-config.example.yaml"))
            .expect("example config must exist");
    let parsed = K8sConfig::from_yaml_str(&raw).expect("example config must validate");
    assert_eq!(parsed, K8sConfig::default());
}

#[test]
fn prepared_group_fails_at_freeze_when_process_binding_missing_and_rejects_duplicate_group() {
    let cfg = K8sConfig::default();

    // Missing forge.clients.process must fail at Registry::freeze(), not at runtime.
    let k8s_only = Registry::new()
        .register(register_k8s(cfg.clone()).unwrap())
        .map_err(|r| r.reason().clone())
        .unwrap();
    let freeze_err = k8s_only.freeze().unwrap_err().reason().clone();
    assert_eq!(
        freeze_err,
        ValidationError::MissingRequirement {
            group: "forge.k8s".to_string(),
            binding: "forge.clients.process".to_string(),
        }
    );

    // Duplicate registration of forge.k8s must reject without overwriting.
    let clients = register_clients(
        FacadeConfig::default().with_process(ProcessCoreMode::memory(MemoryProcessClient::new())),
    )
    .unwrap();
    let reg = Registry::new()
        .register(clients)
        .map_err(|r| r.reason().clone())
        .unwrap()
        .register(register_k8s(cfg.clone()).unwrap())
        .map_err(|r| r.reason().clone())
        .unwrap();
    let dup = reg.register(register_k8s(cfg).unwrap()).unwrap_err();
    assert!(matches!(
        dup.reason(),
        RegistrationError::DuplicateGroup(g) if g == "forge.k8s"
    ));
}

fn make_bridge_ctx(
    config: &K8sConfig,
    caller: K8sCallerContext,
) -> (
    MemoryProcessClient,
    K8sBridgeContext<CliK3sClient, CliHelmClient, MemoryHttpProbeClient>,
) {
    let clients_cfg = FacadeConfig::default()
        .with_process(ProcessCoreMode::memory(MemoryProcessClient::new()))
        .with_fs(FsCoreMode::Memory(MemoryFsClient::new()));
    let mem_proc = match &clients_cfg.process {
        Some(CoreMode::Memory(m)) => m.clone(),
        _ => unreachable!(),
    };
    let clients_group = register_clients(clients_cfg).unwrap();
    let k8s_group = register_k8s(config.clone()).unwrap();
    let frozen = Registry::new()
        .register(clients_group)
        .map_err(|r| r.reason().clone())
        .unwrap()
        .register(k8s_group)
        .map_err(|r| r.reason().clone())
        .unwrap()
        .freeze()
        .map_err(|f| f.reason().clone())
        .unwrap();
    let (((), facade_factory), k8s_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(Arc::clone(
        facade.process().unwrap().raw(),
    )));
    let fs_ops = Arc::new(FsService::new(Arc::clone(facade.fs().unwrap().raw())));
    let k3s = k8s_factories
        .k3s
        .bind(Arc::clone(&proc_ops))
        .create()
        .unwrap();
    let helm = k8s_factories.helm.bind(proc_ops).create().unwrap();
    let ctx = K8sBridgeContext {
        caller,
        state: K8sBridgeState::new(
            config.clone(),
            k3s,
            helm,
            MemoryHttpProbeClient::new(),
            fs_ops,
        ),
    };
    (mem_proc, ctx)
}

#[test]
fn postgres_install_rejects_other_namespace_authority_before_helm_io() {
    let cfg = K8sConfig::default();
    let bridge = build_bridge(&cfg).unwrap();
    let (process, context) = make_bridge_ctx(&cfg, K8sCallerContext::mutating_namespace("storage"));
    let route = RouteKey::new(forge_k8s::bridge::ROUTE_POSTGRES_INSTALL, CONTRACT_VERSION).unwrap();
    let envelope = Envelope::new(
        Header::new(route, "postgres-denied").unwrap(),
        K8sPayload::PostgresInstall,
    );
    let error = bridge.dispatch(envelope, &context).unwrap_err();
    assert!(matches!(error, DispatchError::Admission(_)));
    assert!(process.recorded_requests().is_empty());
}

#[test]
fn host_postgres_client_stop_requires_host_scope_and_targets_fixed_units() {
    let cfg = K8sConfig::default();
    let bridge = build_bridge(&cfg).unwrap();
    let route = RouteKey::new(
        forge_k8s::bridge::ROUTE_POSTGRES_HOST_CLIENTS_STOP,
        CONTRACT_VERSION,
    )
    .unwrap();
    for caller in [
        K8sCallerContext::read_only(),
        K8sCallerContext::mutating_namespace("database"),
    ] {
        let (process, context) = make_bridge_ctx(&cfg, caller);
        let envelope = Envelope::new(
            Header::new(route.clone(), "host-stop-denied").unwrap(),
            K8sPayload::StopHostPostgresClients,
        );
        assert!(matches!(
            bridge.dispatch(envelope, &context),
            Err(DispatchError::Admission(_))
        ));
        assert!(process.recorded_requests().is_empty());
    }

    let request =
        build_k3s_process_request(&cfg.k3s, &K3sRequest::StopHostPostgresClients).unwrap();
    assert_eq!(
        request.argv,
        [
            "/usr/bin/systemctl",
            "--no-ask-password",
            "stop",
            "--",
            "forge-agent-runner.service",
            "forge-coding-worker.service",
            "forge-codex-author-worker.service",
            "forge-gemini-worker.service",
            "forge-grok-worker.service",
            "forge-publication-worker.service",
        ]
    );
    assert_eq!(request.stdin, StdinPolicy::Null);
    assert_eq!(
        request.timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(120))
    );
}

#[test]
fn postgres_sql_requires_mutating_k3s_database_scope() {
    let cfg = K8sConfig::default();
    let bridge = build_bridge(&cfg).unwrap();
    let route = RouteKey::new(forge_k8s::bridge::ROUTE_POSTGRES_SQL, CONTRACT_VERSION).unwrap();
    for caller in [
        K8sCallerContext::mutating_namespace("storage"),
        K8sCallerContext {
            target_namespace: Some("database".into()),
            ..K8sCallerContext::read_only()
        },
    ] {
        let (process, context) = make_bridge_ctx(&cfg, caller);
        let envelope = Envelope::new(
            Header::new(route.clone(), "sql-denied").unwrap(),
            K8sPayload::PostgresSql("/unused.sql".into()),
        );
        assert!(matches!(
            bridge.dispatch(envelope, &context),
            Err(DispatchError::Admission(_))
        ));
        assert!(process.recorded_requests().is_empty());
    }
}

#[test]
fn bridge_rejects_unauthenticated_disallowed_namespace_mutation_and_mismatch_with_zero_io() {
    let cfg = K8sConfig::default();
    let bridge = build_bridge(&cfg).unwrap();

    // 1. Unauthenticated caller denied before touching IoClient.
    let (proc1, ctx1) = make_bridge_ctx(
        &cfg,
        K8sCallerContext {
            authenticated: false,
            ..K8sCallerContext::read_only()
        },
    );
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_K3S_STATUS, CONTRACT_VERSION).unwrap(),
                    "r1",
                )
                .unwrap(),
                K8sPayload::K3sStatus,
            ),
            &ctx1,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
    assert!(proc1.recorded_requests().is_empty());

    // 2. Disallowed namespace in caller context denied at admission.
    let (proc2, ctx2) = make_bridge_ctx(&cfg, K8sCallerContext::mutating_namespace("kube-system"));
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_HELM_STATUS, CONTRACT_VERSION).unwrap(),
                    "r2",
                )
                .unwrap(),
                K8sPayload::HelmStatus(forge_k8s::helm::tasks::HelmStatusInput {
                    release: "forge-hello".into(),
                    namespace: "kube-system".into(),
                }),
            ),
            &ctx2,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
    assert!(proc2.recorded_requests().is_empty());

    // 3. Read-only caller denied on mutating namespace route before IoClient.
    let (proc3, ctx3) = make_bridge_ctx(&cfg, K8sCallerContext::read_only());
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_K3S_NAMESPACES, CONTRACT_VERSION).unwrap(),
                    "r3",
                )
                .unwrap(),
                K8sPayload::K3sNamespaces(K3sNamespacesInput::default()),
            ),
            &ctx3,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
    assert!(proc3.recorded_requests().is_empty());

    // 4. Dry-run-only caller cannot run live mutation on helm.upgrade_install.
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_HELM_UPGRADE_INSTALL, CONTRACT_VERSION).unwrap(),
                    "r4",
                )
                .unwrap(),
                K8sPayload::HelmUpgradeInstall(HelmUpgradeInstallInput {
                    release: "forge-hello".into(),
                    chart_dir: PathBuf::from("forge-hello"),
                    namespace: "mission-control".into(),
                    values_files: vec![],
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                    dry_run: false,
                    atomic: false,
                    wait: true,
                    timeout_secs: 60,
                    create_namespace: false,
                }),
            ),
            &ctx3,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        DispatchError::Handler(K8sError::Admission(_))
    ));
    assert!(proc3.recorded_requests().is_empty());

    // 5. Payload variant mismatch fails before execution.
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_HELM_TEMPLATE, CONTRACT_VERSION).unwrap(),
                    "r5",
                )
                .unwrap(),
                K8sPayload::K3sStatus,
            ),
            &ctx3,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::PayloadMismatch(_)));
    assert!(proc3.recorded_requests().is_empty());

    // 6. Unknown route fails before execution.
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new("k3s.unknown", CONTRACT_VERSION).unwrap(),
                    "r6",
                )
                .unwrap(),
                K8sPayload::K3sStatus,
            ),
            &ctx2,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::UnknownRoute(_)));

    // 7. Live smoke without ephemeral flag rejected at admission.
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(
                    RouteKey::new(ROUTE_K3S_LIVE_SMOKE, CONTRACT_VERSION).unwrap(),
                    "r7",
                )
                .unwrap(),
                K8sPayload::K3sLiveSmoke(LiveK3sSmokeInput {
                    opt_in_live_cluster: false,
                    release: "hello-smoke".into(),
                    namespace: "forge-hello-smoke-1".into(),
                    chart_dir: PathBuf::from("forge-hello"),
                    values_files: vec![],
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                    probe_host: "127.0.0.1".into(),
                    probe_port: 8080,
                    probe_timeout_ms: 1000,
                    wait_timeout_secs: 30,
                    require_pinned_digest: true,
                    require_network_policy: true,
                    keep_namespace: false,
                    receipt_output_path: None,
                }),
            ),
            &ctx3,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
}

#[test]
fn host_cutover_controls_only_the_selected_application_unit() {
    use forge_k8s::port::HostService;

    for (service, unit) in [
        (HostService::Ci, "forge-ci-service.service"),
        (HostService::Mcp, "homelab-mcp.service"),
        (HostService::SourceAgent, "homelab-agent.service"),
    ] {
        for (enabled, action) in [(false, "disable"), (true, "enable")] {
            let request = build_k3s_process_request(
                &K8sConfig::default().k3s,
                &K3sRequest::ControlHostService { service, enabled },
            )
            .unwrap();
            assert_eq!(
                request.argv,
                [
                    "/usr/bin/systemctl",
                    "--no-ask-password",
                    action,
                    "--now",
                    "--",
                    unit,
                ],
            );
            assert_eq!(request.stdin, StdinPolicy::Null);
        }
    }
}
