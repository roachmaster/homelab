//! Layer 1 unit tests for `forge_k8s::mac_node`:
//! pure freeze-time config validation, per-repo SSH deploy key enforcement,
//! Stage-0 `mappings.txt` parity, UTC RFC-3339 timestamps, PodList node filtering,
//! checked-in `forge-mac-egress` Helm chart contracts, and `Bridge` admission.

use forge_clients::boot::{CoreMode, FacadeConfig, FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessOps, ProcessService};
use forge_clients::register as register_clients;
use forge_core::bootstrap::Registry;
use forge_core::bridge::DispatchError;
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::Factory;
use forge_k8s::assembly::register as register_k8s;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_MAC_NODE_VALIDATE_CONFIG,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::describe::K8sCommandCatalog;
use forge_k8s::mac_node::kube_api::{build_node_object_json, parse_assigned_pods_json};
use forge_k8s::mac_node::{
    format_mappings_txt, format_unix_rfc3339, format_unix_rfc3339_micro, parse_mappings_txt,
    BundleMappingEntry, MacNodeCapacity, MacNodeConfig, MacNodeSpec, MacNodeTaint, MacPodPhase,
    MacRepoEgressConfig, DEFAULT_MAC_EGRESS_NAMESPACE, DEFAULT_MAC_NODE_NAME, EGRESS_GOOGLE_DRIVE,
    LABEL_FORGE_EGRESS, LABEL_FORGE_NODE,
};
use forge_k8s::port::MemoryHttpProbeClient;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    std::fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn valid_sample_config() -> MacNodeConfig {
    MacNodeConfig {
        api_server_url: "https://198.51.100.10:6443".to_string(),
        mac_base_path: PathBuf::from("/Users/example-operator"),
        volume_base_path: PathBuf::from("/Volumes/ForgeSSD"),
        ca_cert_path: PathBuf::from(".config/forge-mac-node/k3s-ca.crt"),
        bearer_token_path: PathBuf::from(".config/forge-mac-node/mac-mini.token"),
        node_name: DEFAULT_MAC_NODE_NAME.to_string(),
        egress_namespace: DEFAULT_MAC_EGRESS_NAMESPACE.to_string(),
        lease_namespace: "kube-node-lease".to_string(),
        outbox_dir: PathBuf::from("ide/bundles"),
        quarantine_dir: PathBuf::from("ide/quarantine/empty-verify.git"),
        git_program: "/usr/bin/git".to_string(),
        ssh_program: "/usr/bin/ssh".to_string(),
        arch: "arm64".to_string(),
        lease_duration_secs: 40,
        heartbeat_interval_secs: 10,
        request_timeout_secs: 15,
        git_timeout_secs: 120,
        max_bundle_bytes: 128 * 1024 * 1024,
        capacity: MacNodeCapacity::default(),
        repos: vec![
            MacRepoEgressConfig {
                name: "homelab".to_string(),
                remote_url: "git@github.com:<GITHUB_OWNER>/homelab.git".to_string(),
                mirror_path: PathBuf::from("ide/mirrors/homelab.git"),
                ssh_deploy_key_path: PathBuf::from(".ssh/forge_mac_egress_homelab_ed25519"),
                known_hosts_path: PathBuf::from(".ssh/known_hosts"),
            },
            MacRepoEgressConfig {
                name: "software-rf".to_string(),
                remote_url: "git@github.com:<GITHUB_OWNER>/software-rf.git".to_string(),
                mirror_path: PathBuf::from("ide/mirrors/software-rf.git"),
                ssh_deploy_key_path: PathBuf::from(".ssh/forge_mac_egress_software_rf_ed25519"),
                known_hosts_path: PathBuf::from(".ssh/known_hosts"),
            },
        ],
    }
}

#[test]
fn mac_node_example_yaml_validates_and_enforces_per_repo_ssh_deploy_key_rules() {
    let example_path = repo_root().join("src/resources/deploy/k8s/examples/mac-node.example.yaml");
    let raw = std::fs::read_to_string(&example_path).expect("mac-node.example.yaml must exist");
    let parsed = MacNodeConfig::from_yaml_str(&raw).expect("example mac-node YAML must validate");
    assert_eq!(parsed, valid_sample_config());

    // Base path + relative path resolution for Mac-local and external-volume paths.
    assert_eq!(
        parsed.resolved_ca_cert_path(),
        PathBuf::from("/Users/example-operator/.config/forge-mac-node/k3s-ca.crt")
    );
    assert_eq!(
        parsed.resolved_bearer_token_path(),
        PathBuf::from("/Users/example-operator/.config/forge-mac-node/mac-mini.token")
    );
    assert_eq!(
        parsed.resolved_outbox_dir(),
        PathBuf::from("/Volumes/ForgeSSD/ide/bundles")
    );
    assert_eq!(
        parsed.resolved_quarantine_dir(),
        PathBuf::from("/Volumes/ForgeSSD/ide/quarantine/empty-verify.git")
    );
    assert_eq!(
        parsed.resolved_repo_mirror_path(&parsed.repos[0]),
        PathBuf::from("/Volumes/ForgeSSD/ide/mirrors/homelab.git")
    );
    assert_eq!(
        parsed.resolved_repo_ssh_deploy_key_path(&parsed.repos[0]),
        PathBuf::from("/Users/example-operator/.ssh/forge_mac_egress_homelab_ed25519")
    );
    assert_eq!(
        parsed.resolved_repo_known_hosts_path(&parsed.repos[0]),
        PathBuf::from("/Users/example-operator/.ssh/known_hosts")
    );

    // Missing ssh_deploy_key_path in YAML must fail deserialization immediately.
    let missing_key_yaml = raw.replace(
        "ssh_deploy_key_path: \".ssh/forge_mac_egress_homelab_ed25519\"\n",
        "",
    );
    assert!(MacNodeConfig::from_yaml_str(&missing_key_yaml).is_err());

    // Deploy key resolving inside Google Drive outbox must fail closed so private keys never sync to Drive.
    let mut key_in_outbox = valid_sample_config();
    key_in_outbox.mac_base_path = PathBuf::from("/Volumes/ForgeSSD");
    key_in_outbox.repos[0].ssh_deploy_key_path = PathBuf::from("ide/bundles/homelab_id_ed25519");
    assert!(key_in_outbox.validate().is_err());

    // Absolute paths, `..`, `.`, trailing slashes, spaces, or shell metacharacters in relative fields fail closed.
    for bad_rel_path in [
        "/Users/leonardo/.ssh/id_ed25519",
        ".ssh/key with space",
        ".ssh/key;rm",
        ".ssh/../id_ed25519",
        "./id_ed25519",
        ".ssh/sub/",
        "",
    ] {
        let mut bad_key = valid_sample_config();
        bad_key.repos[0].ssh_deploy_key_path = PathBuf::from(bad_rel_path);
        assert!(
            bad_key.validate().is_err(),
            "expected ssh_deploy_key_path `{bad_rel_path}` to be rejected"
        );

        let mut bad_outbox = valid_sample_config();
        bad_outbox.outbox_dir = PathBuf::from(bad_rel_path);
        assert!(
            bad_outbox.validate().is_err(),
            "expected outbox_dir `{bad_rel_path}` to be rejected"
        );
    }

    // Relative paths or traversal in mac_base_path / volume_base_path must fail closed.
    for bad_base in ["relative/base", "/Users/../etc", "/Volumes/ForgeSSD/"] {
        let mut bad_mac = valid_sample_config();
        bad_mac.mac_base_path = PathBuf::from(bad_base);
        assert!(
            bad_mac.validate().is_err(),
            "expected mac_base_path `{bad_base}` to be rejected"
        );

        let mut bad_vol = valid_sample_config();
        bad_vol.volume_base_path = PathBuf::from(bad_base);
        assert!(
            bad_vol.validate().is_err(),
            "expected volume_base_path `{bad_base}` to be rejected"
        );
    }

    // Non-SSH remote URL must fail closed when SSH deploy keys are mandatory.
    let mut https_remote = valid_sample_config();
    https_remote.repos[0].remote_url = "https://github.com/roachmaster/homelab.git".into();
    assert!(https_remote.validate().is_err());

    // Duplicate repo slug must fail closed.
    let mut dup_repo = valid_sample_config();
    dup_repo.repos[1].name = "homelab".into();
    assert!(dup_repo.validate().is_err());

    // Heartbeat interval >= lease duration must fail closed.
    let mut bad_cadence = valid_sample_config();
    bad_cadence.heartbeat_interval_secs = 40;
    assert!(bad_cadence.validate().is_err());
}

#[test]
fn mappings_txt_parser_and_formatter_preserve_stage0_parity() {
    let stage0 = "\
# repo bundle mappings — generated 2026-12-08T14:15:39Z by forge-mac-node
# repo  bundle  head_sha  bytes
homelab homelab-2ac697d8.bundle 2ac697d817193f7350b7e19fe3cded453d66d8b3 24797679
software-rf software-rf-484ec859.bundle 484ec859a6ce6e80b45e95f7857773ad0a46c392 2046212
";
    let entries = parse_mappings_txt(stage0).unwrap();
    assert_eq!(
        entries,
        vec![
            BundleMappingEntry {
                repo: "homelab".into(),
                bundle: "homelab-2ac697d8.bundle".into(),
                head_sha: "2ac697d817193f7350b7e19fe3cded453d66d8b3".into(),
                bytes: 24_797_679,
            },
            BundleMappingEntry {
                repo: "software-rf".into(),
                bundle: "software-rf-484ec859.bundle".into(),
                head_sha: "484ec859a6ce6e80b45e95f7857773ad0a46c392".into(),
                bytes: 2_046_212,
            },
        ]
    );

    let reversed = vec![entries[1].clone(), entries[0].clone()];
    let rendered = format_mappings_txt(&reversed, "2026-12-08T14:15:39Z");
    assert_eq!(rendered, stage0);

    assert!(parse_mappings_txt("homelab only-three-cols 2ac697d8\n").is_err());
    assert!(parse_mappings_txt("homelab homelab.bundle NOT_HEX_SHA 123\n").is_err());
}

#[test]
fn rfc3339_clock_and_podlist_filter_enforce_utc_and_node_assignment() {
    assert_eq!(format_unix_rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(
        format_unix_rfc3339_micro(1_796_739_339),
        "2026-12-08T14:15:39.000000Z"
    );

    let pod_list_json = r#"{
        "items": [
            {
                "metadata": {
                    "name": "foreign-linux-pod",
                    "namespace": "mac-egress",
                    "uid": "uid-linux",
                    "resourceVersion": "10"
                },
                "spec": {
                    "nodeName": "mission-control",
                    "containers": [{ "name": "worker" }]
                },
                "status": { "phase": "Pending" }
            },
            {
                "metadata": {
                    "name": "mac-egress-refresh-abc",
                    "namespace": "mac-egress",
                    "uid": "uid-mac-1",
                    "resourceVersion": "11",
                    "annotations": {
                        "forge.mac-egress/repos": "homelab, software-rf"
                    }
                },
                "spec": {
                    "nodeName": "mac-mini",
                    "tolerations": [
                        {
                            "key": "dedicated",
                            "operator": "Equal",
                            "value": "mac-egress",
                            "effect": "NoSchedule"
                        }
                    ],
                    "containers": [{ "name": "egress" }]
                },
                "status": { "phase": "Pending" }
            }
        ]
    }"#;

    let assigned = parse_assigned_pods_json(pod_list_json, "mac-mini").unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].name, "mac-egress-refresh-abc");
    assert_eq!(assigned[0].phase, MacPodPhase::Pending);
    assert!(assigned[0].tolerates_mac_egress);
    assert_eq!(assigned[0].requested_repos, vec!["homelab", "software-rf"]);
}

#[test]
fn checked_in_forge_mac_egress_chart_enforces_rbac_admission_job_and_optional_cronjob() {
    let chart = repo_root().join("src/resources/deploy/k8s/charts/forge-mac-egress");
    for rel in [
        "Chart.yaml",
        "values.yaml",
        "templates/namespace.yaml",
        "templates/node.yaml",
        "templates/serviceaccount.yaml",
        "templates/rbac.yaml",
        "templates/validatingadmissionpolicy.yaml",
        "templates/networkpolicy.yaml",
        "templates/job.yaml",
        "templates/cronjob.yaml",
    ] {
        assert!(chart.join(rel).is_file(), "missing chart file {rel}");
    }

    let values = std::fs::read_to_string(chart.join("values.yaml")).unwrap();
    assert!(!values.contains(":latest"));
    assert!(!values.contains("@sha256:"));
    assert!(values.contains("roleImage: \"ghcr.io/homelab-forge/forge-mac-egress-role:v1\""));
    assert!(values.contains("automountServiceAccountToken: false"));
    assert!(values.contains("readOnlyRootFilesystem: true"));
    assert!(values.contains("job:\n  enabled: true"));
    assert!(values.contains("cronjob:\n  enabled: false"));

    let rbac = std::fs::read_to_string(chart.join("templates/rbac.yaml")).unwrap();
    assert!(rbac.contains("resourceNames:"));
    assert!(!rbac.contains("\"*\""));

    let vap =
        std::fs::read_to_string(chart.join("templates/validatingadmissionpolicy.yaml")).unwrap();
    assert!(vap.contains("object.spec.nodeName =="));
}

#[test]
fn bridge_route_validates_mac_node_config_and_denies_unauthorized_callers_with_zero_io() {
    let catalog = K8sCommandCatalog;
    assert!(validate_descriptors(catalog.descriptors()).is_ok());
    assert!(catalog
        .descriptors()
        .iter()
        .any(|d| d.name == ROUTE_MAC_NODE_VALIDATE_CONFIG));

    let k8s_cfg = K8sConfig::default();
    let bridge = build_bridge(&k8s_cfg).unwrap();

    let example_raw = std::fs::read_to_string(
        repo_root().join("src/resources/deploy/k8s/examples/mac-node.example.yaml"),
    )
    .unwrap();

    let build_ctx = |caller: K8sCallerContext| {
        let mem_fs = MemoryFsClient::new();
        mem_fs.seed_file("/cfg/mac-node.yaml", example_raw.as_bytes().to_vec());
        let clients_cfg = FacadeConfig::default()
            .with_process(ProcessCoreMode::memory(MemoryProcessClient::new()))
            .with_fs(FsCoreMode::Memory(mem_fs.clone()));
        let mem_proc = match &clients_cfg.process {
            Some(CoreMode::Memory(m)) => m.clone(),
            _ => unreachable!(),
        };
        let frozen = Registry::new()
            .register(register_clients(clients_cfg).unwrap())
            .map_err(|r| r.reason().clone())
            .unwrap()
            .register(register_k8s(k8s_cfg.clone()).unwrap())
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
        (
            mem_fs,
            mem_proc,
            K8sBridgeContext {
                caller,
                state: K8sBridgeState::new(
                    k8s_cfg.clone(),
                    k3s,
                    helm,
                    MemoryHttpProbeClient::new(),
                    fs_ops,
                ),
            },
        )
    };

    // Unauthenticated caller denied before touching FsOps.
    let (fs_unauth, _, ctx_unauth) = build_ctx(K8sCallerContext {
        authenticated: false,
        ..K8sCallerContext::read_only()
    });
    let route = RouteKey::new(ROUTE_MAC_NODE_VALIDATE_CONFIG, CONTRACT_VERSION).unwrap();
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(route.clone(), "mac-unauth").unwrap(),
                K8sPayload::MacNodeValidateConfig(PathBuf::from("/cfg/mac-node.yaml")),
            ),
            &ctx_unauth,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
    assert!(fs_unauth.recorded_requests().is_empty());

    // Foreign namespace caller denied before touching FsOps.
    let (fs_foreign, _, ctx_foreign) = build_ctx(K8sCallerContext::mutating_namespace("storage"));
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(route.clone(), "mac-foreign").unwrap(),
                K8sPayload::MacNodeValidateConfig(PathBuf::from("/cfg/mac-node.yaml")),
            ),
            &ctx_foreign,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::Admission(_)));
    assert!(fs_foreign.recorded_requests().is_empty());

    // Payload mismatch denied before touching FsOps.
    let (fs_mismatch, _, ctx_ok) = build_ctx(K8sCallerContext {
        target_namespace: Some("mac-egress".into()),
        ..K8sCallerContext::read_only()
    });
    let err = bridge
        .dispatch(
            Envelope::new(
                Header::new(route.clone(), "mac-mismatch").unwrap(),
                K8sPayload::K3sStatus,
            ),
            &ctx_ok,
        )
        .unwrap_err();
    assert!(matches!(err, DispatchError::PayloadMismatch(_)));
    assert!(fs_mismatch.recorded_requests().is_empty());

    // Authorized mac-egress read-only caller validates config cleanly.
    let out = bridge
        .dispatch(
            Envelope::new(
                Header::new(route, "mac-valid").unwrap(),
                K8sPayload::MacNodeValidateConfig(PathBuf::from("/cfg/mac-node.yaml")),
            ),
            &ctx_ok,
        )
        .unwrap();
    assert_eq!(
        out.payload,
        K8sResponse::MacNodeConfigValidated {
            node_name: "mac-mini".into(),
            egress_namespace: "mac-egress".into(),
            outbox_dir: PathBuf::from("/Volumes/ForgeSSD/ide/bundles"),
            repos: vec!["homelab".into(), "software-rf".into()],
        }
    );
}

#[test]
fn checked_in_launchdaemon_plist_enforces_tn3179_system_daemon_and_outbox_pathstate() {
    let plist_path =
        repo_root().join("src/resources/deploy/k8s/examples/com.forgelab.forge-mac-node.plist");
    let raw = std::fs::read_to_string(&plist_path).expect("LaunchDaemon plist example must exist");

    // Must run as UID 0 root system LaunchDaemon (no UserName/GroupName/InitGroups so macOS TN3179
    // allows LAN access), target /usr/local/bin/forge-mac-node, use expanded/templated paths
    // (no `~`), and gate KeepAlive PathState on the templated outbox directory.
    assert!(raw.contains("<string>com.forgelab.forge-mac-node</string>"));
    assert!(!raw.contains("<key>UserName</key>"));
    assert!(!raw.contains("<key>GroupName</key>"));
    assert!(!raw.contains("<key>InitGroups</key>"));
    assert!(raw.contains("<string>/usr/local/bin/forge-mac-node</string>"));
    assert!(raw.contains("<key>PathState</key>"));
    assert!(raw.contains("<key>__FORGE_OUTBOX_DIR__</key>\n      <true/>"));
    assert!(!raw.contains("~/."));
    assert!(!raw.contains("LaunchAgents"));
}

#[test]
fn build_node_object_json_preserves_pod_cidrs_and_metadata_on_update_and_is_minimal_on_create() {
    let spec = MacNodeSpec {
        node_name: "mac-mini".into(),
        labels: BTreeMap::from([
            (LABEL_FORGE_NODE.to_string(), "mac-mini".to_string()),
            (
                LABEL_FORGE_EGRESS.to_string(),
                EGRESS_GOOGLE_DRIVE.to_string(),
            ),
        ]),
        taint: MacNodeTaint::dedicated_mac_egress(),
        capacity: MacNodeCapacity::default(),
        os: "darwin".into(),
        arch: "arm64".into(),
        kubelet_version: "v1.31.0-forge-mac-stage1".into(),
        timestamp_rfc3339: "2026-12-09T12:00:00Z".into(),
    };

    // Case 1: Precreated Node with Helm labels/annotations and node-controller podCIDRs.
    let existing = json!({
        "apiVersion": "v1",
        "kind": "Node",
        "metadata": {
            "name": "mac-mini",
            "resourceVersion": "42",
            "labels": {
                "app.kubernetes.io/managed-by": "Helm",
                "forge/node": "mac-mini"
            },
            "annotations": {
                "meta.helm.sh/release-name": "forge-mac-egress",
                "meta.helm.sh/release-namespace": "mac-egress"
            }
        },
        "spec": {
            "podCIDR": "10.42.1.0/24",
            "podCIDRs": ["10.42.1.0/24"],
            "taints": [
                {
                    "key": "dedicated",
                    "value": "mac-egress",
                    "effect": "NoSchedule"
                }
            ]
        }
    });

    let put_doc = build_node_object_json(&spec, Some(&existing));
    assert_eq!(put_doc["metadata"]["resourceVersion"], "42");
    assert_eq!(
        put_doc["metadata"]["labels"]["app.kubernetes.io/managed-by"],
        "Helm"
    );
    assert_eq!(put_doc["metadata"]["labels"]["forge/node"], "mac-mini");
    assert_eq!(
        put_doc["metadata"]["labels"]["forge/egress"],
        EGRESS_GOOGLE_DRIVE
    );
    assert_eq!(put_doc["metadata"]["labels"]["kubernetes.io/os"], "darwin");
    assert_eq!(
        put_doc["metadata"]["annotations"]["meta.helm.sh/release-name"],
        "forge-mac-egress"
    );
    assert_eq!(
        put_doc["metadata"]["annotations"]["meta.helm.sh/release-namespace"],
        "mac-egress"
    );
    assert_eq!(put_doc["spec"]["podCIDR"], "10.42.1.0/24");
    assert_eq!(put_doc["spec"]["podCIDRs"], json!(["10.42.1.0/24"]));
    assert_eq!(
        put_doc["spec"]["taints"],
        json!([{
            "key": "dedicated",
            "value": "mac-egress",
            "effect": "NoSchedule",
        }])
    );

    // Case 2: No existing Node -> minimal POST body without resourceVersion, annotations, or podCIDR(s).
    let post_doc = build_node_object_json(&spec, None);
    assert!(post_doc["metadata"].get("resourceVersion").is_none());
    assert!(post_doc["metadata"].get("annotations").is_none());
    assert!(post_doc["spec"].get("podCIDR").is_none());
    assert!(post_doc["spec"].get("podCIDRs").is_none());
    assert_eq!(post_doc["metadata"]["labels"]["forge/node"], "mac-mini");
    assert_eq!(
        post_doc["metadata"]["labels"]["kubernetes.io/hostname"],
        "mac-mini"
    );
    assert_eq!(
        post_doc["spec"]["taints"],
        json!([{
            "key": "dedicated",
            "value": "mac-egress",
            "effect": "NoSchedule",
        }])
    );
}
