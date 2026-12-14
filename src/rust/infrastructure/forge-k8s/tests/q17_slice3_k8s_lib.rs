//! Q17 Slice 3 library behavioral tests for `forge-k8s`:
//! - `k3s::agent_job::run` (dry-run + apply over `MemoryProcessClient`)
//! - `recorded::RecordedHelmClient` (full HelmRequest variant coverage)
//! - `bridge::build_bridge` routes (fixture cleanup, workload logs, pg manager creds,
//!   host service control, stop host pg clients, helm mutation/namespace admission,
//!   mac-node validate-config)
//! - `pod_gc::reaper` (`PodGcConfig::validate`, `PodGcPhase`, `PodGcTask` edge cases)
//! - `host_firewall` (`load_policy` errors, `reconcile` drift/shadow/apply/error paths)

use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::ProcessService;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_HELM_STATUS, ROUTE_HELM_TEMPLATE, ROUTE_HELM_UNINSTALL,
    ROUTE_HELM_UPGRADE_INSTALL, ROUTE_HOST_SERVICE_CONTROL, ROUTE_K3S_NAMESPACES,
    ROUTE_MAC_NODE_VALIDATE_CONFIG, ROUTE_MCP_VERIFY_SECRET, ROUTE_POSTGRES_HOST_CLIENTS_STOP,
    ROUTE_POSTGRES_MANAGER_CREDENTIALS, ROUTE_REMOVE_FIXTURE, ROUTE_WORKLOAD_LOGS,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::helm::tasks::{
    HelmStatusInput, HelmTemplateInput, HelmUninstallInput, HelmUpgradeInstallInput,
};
use forge_k8s::host_firewall::{load_policy, observed_ruleset_json, reconcile, Outcome};
use forge_k8s::k3s::tasks::K3sNamespacesInput;
use forge_k8s::mcp_release::Verifiers;
use forge_k8s::pod_gc::{
    parse_namespace_pods_json, MemoryPodGcKubeClient, PodGcConfig, PodGcInput, PodGcPhase,
    PodGcTask,
};
use forge_k8s::port::{
    HelmRequest, HelmResponse, HostService, HttpProbeRequest, HttpProbeResponse, K3sRequest,
    K3sResponse, NoopSleeper, WorkloadLogTarget,
};
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// 1. k3s::agent_job::run

#[test]
fn agent_job_run_renders_dry_run_and_executes_cluster_apply_via_memory_process() {
    let tmp = std::env::temp_dir().join(format!("forge-agent-job-q17-{}.md", std::process::id()));
    fs::write(&tmp, "# Test Brief\nRun verification.\n").unwrap();
    let brief_str = tmp.to_str().unwrap().to_string();

    let mem = MemoryProcessClient::new();
    let proc = ProcessService::from_io(mem.clone());

    // Error branches
    assert!(forge_k8s::k3s::agent_job::run(&[], &proc).is_err());
    assert!(forge_k8s::k3s::agent_job::run(&["status".into()], &proc).is_err());
    assert!(forge_k8s::k3s::agent_job::run(&["launch".into()], &proc).is_err());
    assert!(forge_k8s::k3s::agent_job::run(
        &[
            "launch".into(),
            "--agent".into(),
            "unknown".into(),
            "--job".into(),
            "j1".into(),
            "--brief".into(),
            brief_str.clone(),
            "--results".into(),
            "R.md".into(),
            "--dry-run".into(),
        ],
        &proc
    )
    .is_err());
    assert!(forge_k8s::k3s::agent_job::run(
        &[
            "launch".into(),
            "--agent".into(),
            "agy".into(),
            "--job".into(),
            "j1".into(),
            "--brief".into(),
            brief_str.clone(),
            "--results".into(),
            "R.md".into(),
            "--ref".into(),
            "branch".into(),
            "--dry-run".into(),
        ],
        &proc
    )
    .is_err());
    assert!(forge_k8s::k3s::agent_job::run(
        &[
            "launch".into(),
            "--agent".into(),
            "grok".into(),
            "--job".into(),
            "j1".into(),
            "--brief".into(),
            brief_str.clone(),
            "--results".into(),
            "R.md".into(),
            "--ref".into(),
            "bogus".into(),
            "--dry-run".into(),
        ],
        &proc
    )
    .is_err());

    // Dry-run across grok, codex, agy
    for (agent, expected_flag) in [
        ("grok", "--always-approve"),
        ("codex", "exec --json"),
        ("agy", "--dangerously-skip-permissions"),
    ] {
        let out = forge_k8s::k3s::agent_job::run(
            &[
                "launch".into(),
                "--agent".into(),
                agent.into(),
                "--job".into(),
                format!("forge-{agent}-q17"),
                "--brief".into(),
                brief_str.clone(),
                "--results".into(),
                "Q17_RESULTS.md".into(),
                "--dry-run".into(),
            ],
            &proc,
        )
        .expect("dry-run launch");
        assert!(out.contains("kind: ConfigMap"), "{agent}: {out}");
        assert!(out.contains(expected_flag), "{agent}: {out}");
    }
    assert!(mem.recorded_requests().is_empty());

    // Non-dry-run executes 5 k3s commands (tag, delete job, apply cm, apply job, get pods)
    for _ in 0..4 {
        mem.push_exit(0, b"ok\n".to_vec(), Vec::new());
    }
    mem.push_exit(0, b"forge-grok-q17-abc 1/1 Running\n".to_vec(), Vec::new());
    let applied = forge_k8s::k3s::agent_job::run(
        &[
            "launch".into(),
            "--agent".into(),
            "grok".into(),
            "--job".into(),
            "forge-grok-q17".into(),
            "--brief".into(),
            brief_str,
            "--results".into(),
            "Q17_RESULTS.md".into(),
        ],
        &proc,
    )
    .expect("cluster apply");
    assert!(applied.contains("forge-grok-q17-abc"));
    assert_eq!(mem.recorded_requests().len(), 5);

    let _ = fs::remove_file(&tmp);
}

// ---------------------------------------------------------------------------
// 2. RecordedHelmClient (src/recorded/helm.rs)

#[test]
fn recorded_helm_client_handles_all_lifecycle_operations_and_faults() {
    let cluster = RecordedLiveSmokeCluster::new();
    let helm = cluster.helm();

    // Unsupported preparation requests fail with Validation
    assert!(matches!(
        helm.execute(HelmRequest::RepoAdd {
            name: "bitnami".into(),
            url: "https://example.invalid".into(),
            workspace: PathBuf::from("/tmp"),
        })
        .unwrap_err(),
        K8sError::Validation(_)
    ));

    // Version
    let ver = helm.execute(HelmRequest::Version).unwrap();
    assert_eq!(ver.exit_code, 0);
    assert!(ver.stdout.contains("v4.") || ver.stdout.contains("v3."));

    // Lint success & fault
    let lint_ok = helm
        .execute(HelmRequest::Lint {
            chart_dir: PathBuf::from("charts/forge-hello"),
            values_files: vec![],
        })
        .unwrap();
    assert_eq!(lint_ok.exit_code, 0);
    cluster.set_fail_helm_lint(true);
    let lint_fail = helm
        .execute(HelmRequest::Lint {
            chart_dir: PathBuf::from("charts/forge-hello"),
            values_files: vec![],
        })
        .unwrap();
    assert_eq!(lint_fail.exit_code, 1);

    // Template
    let tpl = helm
        .execute(HelmRequest::Template {
            release: "hello".into(),
            chart_dir: PathBuf::from("charts/forge-hello"),
            namespace: "forge-hello".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        })
        .unwrap();
    assert_eq!(tpl.exit_code, 0);
    assert!(tpl.stdout.contains("forge-hello"));

    // UpgradeInstall without namespace -> exit 1
    let missing_ns = helm
        .execute(HelmRequest::UpgradeInstall {
            release: "hello".into(),
            chart_dir: PathBuf::from("charts/forge-hello"),
            namespace: "missing-ns".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
            create_namespace: false,
            dry_run: false,
            atomic: false,
            wait: false,
            timeout_secs: 30,
        })
        .unwrap();
    assert_eq!(missing_ns.exit_code, 1);

    // UpgradeInstall with create_namespace -> exit 0
    let installed = helm
        .execute(HelmRequest::UpgradeInstall {
            release: "hello".into(),
            chart_dir: PathBuf::from("charts/forge-hello"),
            namespace: "forge-hello".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
            create_namespace: true,
            dry_run: false,
            atomic: true,
            wait: true,
            timeout_secs: 30,
        })
        .unwrap();
    assert_eq!(installed.exit_code, 0);

    // Status found & not found
    assert_eq!(
        helm.execute(HelmRequest::Status {
            release: "hello".into(),
            namespace: "forge-hello".into(),
        })
        .unwrap()
        .exit_code,
        0
    );
    assert_eq!(
        helm.execute(HelmRequest::Status {
            release: "absent".into(),
            namespace: "forge-hello".into(),
        })
        .unwrap()
        .exit_code,
        1
    );

    // List
    let listed = helm
        .execute(HelmRequest::List {
            namespace: "forge-hello".into(),
        })
        .unwrap();
    assert_eq!(listed.exit_code, 0);
    assert!(listed.stdout.contains("hello"));

    // Uninstall found, not found (error), not found (ignore)
    assert_eq!(
        helm.execute(HelmRequest::Uninstall {
            release: "hello".into(),
            namespace: "forge-hello".into(),
            ignore_not_found: false,
            wait: false,
            timeout_secs: 30,
        })
        .unwrap()
        .exit_code,
        0
    );
    assert_eq!(
        helm.execute(HelmRequest::Uninstall {
            release: "hello".into(),
            namespace: "forge-hello".into(),
            ignore_not_found: false,
            wait: false,
            timeout_secs: 30,
        })
        .unwrap()
        .exit_code,
        1
    );
    assert_eq!(
        helm.execute(HelmRequest::Uninstall {
            release: "hello".into(),
            namespace: "forge-hello".into(),
            ignore_not_found: true,
            wait: false,
            timeout_secs: 30,
        })
        .unwrap()
        .exit_code,
        0
    );
}

// ---------------------------------------------------------------------------
// 3. Bridge routes (src/bridge/build.rs)

#[derive(Clone, Default)]
struct ScriptedK3s {
    replies: Arc<Mutex<VecDeque<Result<K3sResponse, K8sError>>>>,
}

impl ScriptedK3s {
    fn push_ok(&self, code: i32, stdout: &str, stderr: &str) {
        self.replies.lock().unwrap().push_back(Ok(K3sResponse {
            exit_code: code,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.to_string(),
        }));
    }
}

impl IoClient for ScriptedK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;
    fn execute(&self, _req: Self::Request) -> Result<Self::Response, Self::Error> {
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(K3sResponse {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: String::new(),
            }))
    }
}

#[derive(Clone, Default)]
struct NoopHelm;
impl IoClient for NoopHelm {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;
    fn execute(&self, _req: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(HelmResponse {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone, Default)]
struct NoopProbe;
impl IoClient for NoopProbe {
    type Request = HttpProbeRequest;
    type Response = HttpProbeResponse;
    type Error = K8sError;
    fn execute(&self, _req: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(HttpProbeResponse {
            status_code: 200,
            body: String::new(),
        })
    }
}

fn header_for(route: &str) -> Header {
    Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), "req-q17").unwrap()
}

#[test]
fn bridge_routes_enforce_admission_and_translate_k3s_outcomes() {
    let mut cfg = K8sConfig::default();
    cfg.k3s.allowed_namespaces.push("forge-demo-fixture".into());
    cfg.k3s.allowed_namespaces.push("cicd".into());
    cfg.k3s.allowed_namespaces.push("database".into());
    cfg.helm.allowed_namespaces.push("forge-demo-fixture".into());
    cfg.helm.allowed_namespaces.push("cicd".into());
    cfg.helm.allowed_namespaces.push("database".into());
    let bridge = build_bridge::<ScriptedK3s, NoopHelm, NoopProbe>(&cfg).expect("build bridge");

    let k3s = ScriptedK3s::default();
    let mem_fs = MemoryFsClient::new();
    mem_fs.seed_file(
        PathBuf::from("/mac-node.yaml"),
        br#"
api_server_url: https://192.168.4.162:6443
mac_base_path: /Users/test
volume_base_path: /Volumes/Forge
ca_cert_path: ca.crt
bearer_token_path: token
node_name: mac-mini
egress_namespace: mac-egress
lease_namespace: kube-node-lease
outbox_dir: bundles
quarantine_dir: quarantine.git
git_program: /usr/bin/git
ssh_program: /usr/bin/ssh
arch: arm64
lease_duration_secs: 40
heartbeat_interval_secs: 10
request_timeout_secs: 10
git_timeout_secs: 60
max_bundle_bytes: 16777216
repos:
  - name: homelab
    remote_url: git@github.com:roachmaster/homelab.git
    mirror_path: mirrors/homelab.git
    ssh_deploy_key_path: .ssh/deploy_key
    known_hosts_path: .ssh/known_hosts
"#
        .to_vec(),
    );
    let state = K8sBridgeState {
        config: cfg.clone(),
        k3s: k3s.clone(),
        helm: NoopHelm,
        http: NoopProbe,
        fs: Arc::new(FsService::from_io(mem_fs)),
        sleeper: Arc::new(NoopSleeper),
    };

    let caller = K8sCallerContext::mutating_namespace("forge-demo-fixture");

    // 1. RemoveFixture: non-fixture namespace rejected, ok, and kubectl delete failure
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_REMOVE_FIXTURE),
                    K8sPayload::RemoveFixture("cicd".into()),
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Admission(_)
            | forge_core::bridge::DispatchError::Handler(K8sError::Admission(_))
    ));
    k3s.push_ok(0, "", "");
    let resp = bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_REMOVE_FIXTURE),
                K8sPayload::RemoveFixture("forge-demo-fixture".into()),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .unwrap();
    assert!(matches!(resp.payload, K8sResponse::RemoveFixture));
    k3s.push_ok(1, "", "delete failed");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_REMOVE_FIXTURE),
                    K8sPayload::RemoveFixture("forge-demo-fixture".into()),
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::CleanupFailed(_))
    ));

    // 2. McpVerifierSecret namespace mismatch
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_MCP_VERIFY_SECRET),
                    K8sPayload::McpVerifierSecret(Verifiers {
                        namespace: "cicd".into(),
                        name: "sec".into(),
                        file: PathBuf::from("/tmp/v"),
                    }),
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::Admission(_))
    ));

    // 3. WorkloadLogs ok & command failed
    k3s.push_ok(0, "hello logs\n", "");
    let logs = bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_WORKLOAD_LOGS),
                K8sPayload::WorkloadLogs {
                    namespace: "cicd".into(),
                    release: "forge-portal".into(),
                    container: "portal".into(),
                    target: WorkloadLogTarget::Deployment,
                    tail_lines: 50,
                },
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .unwrap();
    assert!(matches!(logs.payload, K8sResponse::WorkloadLogs(s) if s.contains("hello logs")));
    k3s.push_ok(1, "", "pod not found");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_WORKLOAD_LOGS),
                    K8sPayload::WorkloadLogs {
                        namespace: "cicd".into(),
                        release: "forge-portal".into(),
                        container: "portal".into(),
                        target: WorkloadLogTarget::Deployment,
                        tail_lines: 50,
                    },
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::CommandFailed { .. })
    ));

    // 4. PostgresManagerCredentials: exit != 0, bad JSON, incomplete, valid
    let mut pg_caller = K8sCallerContext::read_only();
    pg_caller.target_namespace = Some("database".into());
    k3s.push_ok(1, "", "no secret");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_MANAGER_CREDENTIALS),
                    K8sPayload::PostgresManagerCredentials,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: pg_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::NotReady(_))
    ));
    k3s.push_ok(0, "not-json", "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_MANAGER_CREDENTIALS),
                    K8sPayload::PostgresManagerCredentials,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: pg_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::Validation(_))
    ));
    k3s.push_ok(0, r#"{"databasePassword":"","certificate":"bad"}"#, "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_MANAGER_CREDENTIALS),
                    K8sPayload::PostgresManagerCredentials,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: pg_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::Validation(_))
    ));
    k3s.push_ok(
        0,
        r#"{"databasePassword":"pw","certificate":"-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----"}"#,
        "",
    );
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_MANAGER_CREDENTIALS),
                    K8sPayload::PostgresManagerCredentials,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: pg_caller,
                },
            )
            .unwrap()
            .payload,
        K8sResponse::PostgresManagerCredentials(_)
    ));

    // 5. ControlHostService: wrong host, failed, ok
    let mut host_caller = K8sCallerContext::read_only();
    host_caller.allow_mutation = true;
    host_caller.allow_dry_run_only = false;
    k3s.push_ok(0, "other-host\n", "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_HOST_SERVICE_CONTROL),
                    K8sPayload::ControlHostService {
                        service: HostService::Ci,
                        enabled: true,
                    },
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::Validation(_))
    ));
    k3s.push_ok(0, "mission-control\n", "");
    k3s.push_ok(1, "", "systemctl error");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_HOST_SERVICE_CONTROL),
                    K8sPayload::ControlHostService {
                        service: HostService::Ci,
                        enabled: true,
                    },
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::CommandFailed { .. })
    ));
    k3s.push_ok(0, "mission-control\n", "");
    k3s.push_ok(0, "", "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_HOST_SERVICE_CONTROL),
                    K8sPayload::ControlHostService {
                        service: HostService::Ci,
                        enabled: false,
                    },
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap()
            .payload,
        K8sResponse::HostServiceControlled { enabled: false }
    ));

    // 6. StopHostPostgresClients: wrong host, failed, ok
    k3s.push_ok(0, "wrong-host\n", "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_HOST_CLIENTS_STOP),
                    K8sPayload::StopHostPostgresClients,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::Validation(_))
    ));
    k3s.push_ok(0, "mission-control\n", "");
    k3s.push_ok(1, "", "stop failed");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_HOST_CLIENTS_STOP),
                    K8sPayload::StopHostPostgresClients,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap_err(),
        forge_core::bridge::DispatchError::Handler(K8sError::CommandFailed { .. })
    ));
    k3s.push_ok(0, "mission-control\n", "");
    k3s.push_ok(0, "", "");
    assert!(matches!(
        bridge
            .dispatch(
                Envelope::new(
                    header_for(ROUTE_POSTGRES_HOST_CLIENTS_STOP),
                    K8sPayload::StopHostPostgresClients,
                ),
                &K8sBridgeContext {
                    state: state.clone(),
                    caller: host_caller.clone(),
                },
            )
            .unwrap()
            .payload,
        K8sResponse::HostPostgresClientsStopped
    ));

    // 7. Namespace admission rejections for K3sNamespaces, HelmTemplate, HelmUpgradeInstall, HelmUninstall, HelmStatus
    assert!(bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_K3S_NAMESPACES),
                K8sPayload::K3sNamespaces(K3sNamespacesInput {
                    namespaces: vec!["forbidden-ns".into()],
                }),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .is_err());
    assert!(bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_HELM_TEMPLATE),
                K8sPayload::HelmTemplate(HelmTemplateInput {
                    release: "r".into(),
                    chart_dir: PathBuf::from("c"),
                    namespace: "forbidden-ns".into(),
                    values_files: vec![],
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                }),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .is_err());
    assert!(bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_HELM_UNINSTALL),
                K8sPayload::HelmUninstall(HelmUninstallInput {
                    release: "r".into(),
                    namespace: "forbidden-ns".into(),
                    ignore_not_found: true,
                    wait: false,
                    timeout_secs: 10,
                }),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .is_err());
    assert!(bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_HELM_STATUS),
                K8sPayload::HelmStatus(HelmStatusInput {
                    release: "r".into(),
                    namespace: "forbidden-ns".into(),
                }),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: caller.clone(),
            },
        )
        .is_err());

    // HelmUpgradeInstall with allow_mutation = false and dry_run = false -> rejected
    let mut ro_caller = caller.clone();
    ro_caller.allow_mutation = false;
    assert!(bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_HELM_UPGRADE_INSTALL),
                K8sPayload::HelmUpgradeInstall(HelmUpgradeInstallInput {
                    release: "r".into(),
                    chart_dir: PathBuf::from("c"),
                    namespace: "cicd".into(),
                    values_files: vec![],
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                    create_namespace: false,
                    dry_run: false,
                    atomic: false,
                    wait: false,
                    timeout_secs: 10,
                }),
            ),
            &K8sBridgeContext {
                state: state.clone(),
                caller: ro_caller,
            },
        )
        .is_err());

    // 8. MacNodeValidateConfig through bridge
    let validated = bridge
        .dispatch(
            Envelope::new(
                header_for(ROUTE_MAC_NODE_VALIDATE_CONFIG),
                K8sPayload::MacNodeValidateConfig(PathBuf::from("/mac-node.yaml")),
            ),
            &K8sBridgeContext {
                state,
                caller: host_caller,
            },
        )
        .expect("mac node validate");
    assert!(matches!(
        validated.payload,
        K8sResponse::MacNodeConfigValidated { ref node_name, .. } if node_name == "mac-mini"
    ));
}

// ---------------------------------------------------------------------------
// 4. pod_gc::reaper config validation, phase helpers & task edge cases

#[test]
fn pod_gc_reaper_validates_bounds_and_executes_dry_run_and_limits() {
    // Phase round-trip
    for (s, p) in [
        ("Pending", PodGcPhase::Pending),
        ("Running", PodGcPhase::Running),
        ("Succeeded", PodGcPhase::Succeeded),
        ("Failed", PodGcPhase::Failed),
        ("Other", PodGcPhase::Unknown),
    ] {
        assert_eq!(PodGcPhase::from_k8s_str(s), p);
        assert!(!p.as_k8s_str().is_empty());
    }

    // Config validation failures
    let base = PodGcConfig::default();
    let mut c = base.clone();
    c.namespaces.clear();
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.namespaces = vec!["cicd".into(), "cicd".into()];
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.failed_min_age_secs = 10;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.succeeded_min_age_secs = 10;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.workspace_writer_min_age_secs = 10;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.max_deletes_per_run = 0;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.max_deletes_per_run = 1001;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.request_timeout_secs = 0;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.request_timeout_secs = 121;
    assert!(c.validate().is_err());

    let mut c = base.clone();
    c.ca_cert_path = PathBuf::from("../relative");
    assert!(c.validate().is_err());

    // parse_namespace_pods_json malformed payload
    assert!(parse_namespace_pods_json("{}", "cicd").is_err());

    // PodGcTask dry-run vs max_deletes cap
    let client = MemoryPodGcKubeClient::default();
    let pods = parse_namespace_pods_json(
        &serde_json::json!({
            "items": [
                {
                    "metadata": {"name": "fail-1", "namespace": "cicd", "uid": "u1", "creationTimestamp": "2020-01-01T00:00:00Z"},
                    "status": {"phase": "Failed", "containerStatuses": [{"state": {"terminated": {"finishedAt": "2020-01-01T00:01:00Z"}}}]}
                },
                {
                    "metadata": {"name": "fail-2", "namespace": "cicd", "uid": "u2", "creationTimestamp": "2020-01-01T00:00:00Z"},
                    "status": {"phase": "Failed", "containerStatuses": [{"state": {"terminated": {"finishedAt": "2020-01-01T00:02:00Z"}}}]}
                }
            ]
        })
        .to_string(),
        "cicd",
    )
    .unwrap();
    client.seed_namespace("cicd", pods);
    let mut cfg = PodGcConfig::default();
    cfg.namespaces = vec!["cicd".into()];
    cfg.max_deletes_per_run = 1;
    cfg.dry_run = true;
    let task = PodGcTask::new(cfg, client).unwrap();
    let report = task.run(PodGcInput { now_unix_secs: 1_800_000_000 }).unwrap();
    assert!(report.dry_run);
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(report.cap_deferred, 1);
}

// ---------------------------------------------------------------------------
// 5. host_firewall model + nft reconcile error & apply paths

#[test]
fn host_firewall_reconcile_applies_drift_and_rejects_malformed_policies() {
    let declared_yaml = include_str!(
        "../../../../resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml"
    );
    let policy = load_policy(declared_yaml).expect("declared policy");

    // Empty ruleset observed -> applies full table transaction
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, br#"{"nftables":[]}"#.to_vec(), Vec::new());
    mem.push_exit(0, Vec::new(), Vec::new());
    let proc = ProcessService::from_io(mem.clone());
    let report = reconcile(&proc, &policy).expect("reconcile apply");
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(mem.recorded_requests().len(), 2);

    // nft list failure -> error
    let mem_err = MemoryProcessClient::new();
    mem_err.push_exit(1, Vec::new(), b"permission denied".to_vec());
    let proc_err = ProcessService::from_io(mem_err);
    assert!(reconcile(&proc_err, &policy).is_err());

    // nft apply failure -> error
    let mem_apply_err = MemoryProcessClient::new();
    mem_apply_err.push_exit(0, br#"{"nftables":[]}"#.to_vec(), Vec::new());
    mem_apply_err.push_exit(1, Vec::new(), b"syntax error".to_vec());
    let proc_apply_err = ProcessService::from_io(mem_apply_err);
    assert!(reconcile(&proc_apply_err, &policy).is_err());

    // Observed ruleset already matching -> Converged
    let obs = observed_ruleset_json(std::slice::from_ref(&policy.table), false);
    let mem_ok = MemoryProcessClient::new();
    mem_ok.push_exit(0, obs.into_bytes(), Vec::new());
    let proc_ok = ProcessService::from_io(mem_ok);
    assert_eq!(
        reconcile(&proc_ok, &policy).unwrap().outcome,
        Outcome::Converged
    );

    // Invalid policies rejected
    for bad_yaml in [
        "",
        "table:\n  family: bogus\n  name: forge\n  chains: []\n",
        "table:\n  family: inet\n  name: ''\n  chains: []\n",
    ] {
        assert!(load_policy(bad_yaml).is_err(), "expected error for {bad_yaml:?}");
    }
}

// ---------------------------------------------------------------------------
// 6. helm::postgres::PostgresTask Plan & Install full lifecycle + guards

#[test]
fn postgres_task_plans_and_installs_pinned_release_and_enforces_hashes() {
    use forge_clients::fs::{FsConfig, SystemFsClient};
    use forge_k8s::config::HelmConfig;
    use forge_k8s::helm::postgres::{PostgresAction, PostgresTask, POSTGRES_NAMESPACE};

    let tmp = std::env::temp_dir().join(format!("q17-pg-task-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let chart_root = tmp.join("charts");
    std::fs::create_dir_all(chart_root.join("postgres-release")).unwrap();

    // Admission rejection without database namespace
    let mut denied_cfg = HelmConfig::default();
    denied_cfg.chart_root = chart_root.clone();
    denied_cfg.allowed_namespaces = vec!["cicd".into()];
    let fs: Arc<dyn forge_clients::fs::FsOps> =
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));
    assert!(matches!(
        PostgresTask::new(denied_cfg, NoopHelm, Arc::clone(&fs))
            .run(PostgresAction::Plan)
            .unwrap_err(),
        K8sError::Admission(_)
    ));

    // Scripted Helm client that writes the pulled archive into the workspace stage dir
    #[derive(Clone)]
    struct ScriptedPgHelm {
        archive_bytes: Vec<u8>,
        defaults_yaml: String,
        rendered_yaml: String,
        fail_search: Arc<std::sync::atomic::AtomicBool>,
    }
    impl IoClient for ScriptedPgHelm {
        type Request = HelmRequest;
        type Response = HelmResponse;
        type Error = K8sError;
        fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
            match req {
                HelmRequest::RepoAdd { .. } => Ok(HelmResponse {
                    exit_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                }),
                HelmRequest::SearchRepo { .. } => {
                    if self.fail_search.load(std::sync::atomic::Ordering::SeqCst) {
                        return Ok(HelmResponse {
                            exit_code: 1,
                            stdout: String::new(),
                            stderr: "search err".into(),
                        });
                    }
                    Ok(HelmResponse {
                        exit_code: 0,
                        stdout: r#"[{"name":"cloudpirates/postgres","version":"0.15.2","app_version":"16.4.0"}]"#
                            .into(),
                        stderr: String::new(),
                    })
                }
                HelmRequest::Pull {
                    version, workspace, ..
                } => {
                    std::fs::write(
                        workspace.join(format!("postgres-{version}.tgz")),
                        &self.archive_bytes,
                    )
                    .unwrap();
                    Ok(HelmResponse {
                        exit_code: 0,
                        stdout: String::new(),
                        stderr: String::new(),
                    })
                }
                HelmRequest::ShowValues { .. } => Ok(HelmResponse {
                    exit_code: 0,
                    stdout: self.defaults_yaml.clone(),
                    stderr: String::new(),
                }),
                HelmRequest::Template { .. } => Ok(HelmResponse {
                    exit_code: 0,
                    stdout: self.rendered_yaml.clone(),
                    stderr: String::new(),
                }),
                HelmRequest::Install { .. } => Ok(HelmResponse {
                    exit_code: 0,
                    stdout: "ok".into(),
                    stderr: String::new(),
                }),
                _ => Ok(HelmResponse {
                    exit_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                }),
            }
        }
    }

    let defaults_yaml = r#"
auth:
  database: postgres
  password: ""
  existingSecret: ""
persistence:
  enabled: true
  storageClass: ""
  size: 8Gi
service:
  type: ClusterIP
"#
    .to_string();
    let rendered_yaml = r#"
apiVersion: v1
kind: Secret
metadata:
  name: pg-secret
---
apiVersion: apps/v1
kind: StatefulSet
metadata:
  name: postgres
"#
    .to_string();

    let helm = ScriptedPgHelm {
        archive_bytes: b"fake-tgz-archive-bytes".to_vec(),
        defaults_yaml: defaults_yaml.clone(),
        rendered_yaml: rendered_yaml.clone(),
        fail_search: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };

    let mut cfg = HelmConfig::default();
    cfg.chart_root = chart_root.clone();
    cfg.allowed_namespaces = vec![POSTGRES_NAMESPACE.into()];

    let task = PostgresTask::new(cfg.clone(), helm.clone(), Arc::clone(&fs));

    // 1. Plan (creates data.yaml, postgres-0.15.2.tgz, rendered.yaml, chart.lock.yaml)
    let report = task.run(PostgresAction::Plan).expect("postgres plan");
    assert_eq!(report.version, "0.15.2");
    assert_eq!(report.app_version, "16.4.0");
    assert!(!report.archive_sha256.is_empty());

    // 2. Second Plan reuses existing data.yaml
    let report2 = task.run(PostgresAction::Plan).expect("postgres plan reuse");
    assert_eq!(report2, report);

    // 3. Install using cached archive
    let installed = task.run(PostgresAction::Install).expect("postgres install cached");
    assert_eq!(installed, report);

    // 4. Install when cached archive is absent -> re-pulls and verifies sha256
    std::fs::remove_file(chart_root.join("postgres-release/postgres-0.15.2.tgz")).unwrap();
    let installed2 = task.run(PostgresAction::Install).expect("postgres install repull");
    assert_eq!(installed2, report);

    // 5. Tampered data.yaml fails hash check on Install
    std::fs::write(chart_root.join("postgres-release/data.yaml"), b"tampered: true\n").unwrap();
    assert!(matches!(
        task.run(PostgresAction::Install).unwrap_err(),
        K8sError::Validation(_)
    ));

    // 6. Invalid data.yaml rejected on Plan
    assert!(matches!(
        task.run(PostgresAction::Plan).unwrap_err(),
        K8sError::Validation(_)
    ));

    // 7. Search command failure -> CommandFailed
    helm.fail_search.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        task.run(PostgresAction::Plan).unwrap_err(),
        K8sError::CommandFailed { .. }
    ));

    let _ = std::fs::remove_dir_all(&tmp);
}

// ---------------------------------------------------------------------------
// 7. runtime_release::distribution::GlobalReleasePublisher retries, dead letters & late builds

#[test]
fn global_release_publisher_covers_retries_dead_letters_late_builds_and_staging() {
    use forge_k8s::runtime_release::distribution::{
        sha256_bytes, GlobalReleasePublisher, PublishOutcome, ReleaseArtifact, ReleaseBundleSpec,
        RuntimeRoleKind,
    };
    use forge_k8s::runtime_release::RuntimeRole;

    // RuntimeRole -> RuntimeRoleKind conversions
    for role in [
        RuntimeRole::PgProxy,
        RuntimeRole::Ci,
        RuntimeRole::EventRelay,
        RuntimeRole::ProxyBootstrap,
        RuntimeRole::WorkspaceControl,
    ] {
        let _ = RuntimeRoleKind::from(role);
    }

    let mem = MemoryFsClient::new();
    let global = PathBuf::from("/global-release");
    mem.seed_dir(&global);
    let mut publisher = GlobalReleasePublisher::new(FsService::from_io(mem), global, 2);

    let bin_bytes = b"pg-proxy-binary-v2".to_vec();
    let good_sha = sha256_bytes(&bin_bytes);

    // 1. Mismatched artifact sha -> RetryRecorded (1) then DeadLettered (2)
    let bad_spec = ReleaseBundleSpec {
        version: "000002-bbbbbbbb".into(),
        promotion_seq: 2,
        commit: "b".repeat(40),
        smoke_manifest: BTreeMap::from([("bin/pg-proxy".into(), good_sha.clone())]),
        artifacts: vec![ReleaseArtifact {
            role: RuntimeRoleKind::PgProxy,
            relative_path: "bin/pg-proxy".into(),
            sha256: "0".repeat(64),
            bytes: bin_bytes.clone(),
        }],
    };
    assert!(matches!(
        publisher.publish_bundle(&bad_spec, false, false).unwrap(),
        PublishOutcome::RetryRecorded { attempt: 1, .. }
    ));
    assert!(matches!(
        publisher.publish_bundle(&bad_spec, false, false).unwrap(),
        PublishOutcome::DeadLettered { .. }
    ));
    assert_eq!(publisher.dead_letters().len(), 1);

    // 2. Valid spec: stop_during_staging, stop_before_event, then full Published
    let v2_spec = ReleaseBundleSpec {
        version: "000002-bbbbbbbb".into(),
        promotion_seq: 2,
        commit: "b".repeat(40),
        smoke_manifest: BTreeMap::from([("bin/pg-proxy".into(), good_sha.clone())]),
        artifacts: vec![ReleaseArtifact {
            role: RuntimeRoleKind::PgProxy,
            relative_path: "bin/pg-proxy".into(),
            sha256: good_sha,
            bytes: bin_bytes,
        }],
    };
    assert_eq!(
        publisher.publish_bundle(&v2_spec, true, false).unwrap(),
        PublishOutcome::PartialNotAdvertised
    );
    assert!(!publisher.is_version_discoverable("000002-bbbbbbbb"));
    assert!(matches!(
        publisher.publish_bundle(&v2_spec, false, true).unwrap(),
        PublishOutcome::AwaitingEventAnnouncement { .. }
    ));
    assert!(matches!(
        publisher.publish_bundle(&v2_spec, false, false).unwrap(),
        PublishOutcome::Published(_)
    ));
    assert_eq!(publisher.latest_version(), Some("000002-bbbbbbbb"));
    assert!(publisher.is_version_discoverable("000002-bbbbbbbb"));
    assert_eq!(publisher.emitted_events().len(), 1);

    // 3. Older seq arrives late -> LateBuildRetained without regressing latest
    let v1_bytes = b"pg-proxy-binary-v1".to_vec();
    let v1_sha = sha256_bytes(&v1_bytes);
    let v1_spec = ReleaseBundleSpec {
        version: "000001-aaaaaaaa".into(),
        promotion_seq: 1,
        commit: "a".repeat(40),
        smoke_manifest: BTreeMap::from([("bin/pg-proxy".into(), v1_sha.clone())]),
        artifacts: vec![ReleaseArtifact {
            role: RuntimeRoleKind::PgProxy,
            relative_path: "bin/pg-proxy".into(),
            sha256: v1_sha,
            bytes: v1_bytes,
        }],
    };
    assert!(matches!(
        publisher.publish_bundle(&v1_spec, false, false).unwrap(),
        PublishOutcome::LateBuildRetained { .. }
    ));
    assert_eq!(publisher.retained_late_versions(), &["000001-aaaaaaaa"]);
    assert_eq!(publisher.latest_version(), Some("000002-bbbbbbbb"));
}

#[test]
fn q17_agent_bundle_bootstrap_pod_and_writer_compose_real_clients() {
    use forge_k8s::agent_bundle::{bootstrap_pod, bootstrap_writer, Mounts};

    let tmp = std::env::temp_dir().join(format!(
        "forge-k8s-bootstrap-q17-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let dist = tmp.join("dist");
    let bins = tmp.join("bins");
    let sel = tmp.join("sel");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::create_dir_all(&bins).unwrap();
    std::fs::create_dir_all(&sel).unwrap();

    let mounts = Mounts {
        distribution: &dist,
        binaries: &bins,
        selection: &sel,
    };

    // 1. Wrong writer branch fails closed before composing clients
    assert_eq!(
        bootstrap_writer("agy", "feature/other", mounts).unwrap_err(),
        "wrong writer branch"
    );

    // 2. Matching writer branch composes real FsService + ProcessService and errors on empty mounts
    let mounts2 = Mounts {
        distribution: &dist,
        binaries: &bins,
        selection: &sel,
    };
    let writer_err = bootstrap_writer("agy", "feature/agy", mounts2).unwrap_err();
    assert!(!writer_err.is_empty());

    // 3. bootstrap_pod composes real clients and rejects missing distribution/local bundles
    let mounts3 = Mounts {
        distribution: &dist,
        binaries: &bins,
        selection: &sel,
    };
    let mut warnings = Vec::new();
    let pod_err = bootstrap_pod("agy", "feature/agy", mounts3, &mut warnings).unwrap_err();
    assert!(!pod_err.is_empty());

    // 4. Populate a verified local bundle (with unreadable/empty distribution) to trigger degraded warning path
    let version = "000001-deadbeef";
    let ver_dir = bins.join("versions").join(version);
    std::fs::create_dir_all(&ver_dir).unwrap();
    let bin_bytes = b"#!/bin/sh\necho ok\n";
    std::fs::write(ver_dir.join("forge-agent-proxy"), bin_bytes).unwrap();
    let sha = forge_k8s::runtime_release::distribution::sha256_bytes(bin_bytes);
    let manifest = serde_json::json!({
        "version": version,
        "agent": "agy",
        "files": {
            "forge-agent-proxy": {
                "sha256": sha,
                "mode": "0755"
            }
        }
    });
    std::fs::write(
        ver_dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(bins.join("current"), format!("{version}\n")).unwrap();
    let mounts4 = Mounts {
        distribution: &dist,
        binaries: &bins,
        selection: &sel,
    };
    let mut warn2 = Vec::new();
    let _ = bootstrap_pod("agy", "feature/agy", mounts4, &mut warn2);

    let _ = std::fs::remove_dir_all(&tmp);
}
