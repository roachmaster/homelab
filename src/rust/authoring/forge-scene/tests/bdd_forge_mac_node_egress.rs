//! Layer 3 voice-checked BDD scenarios for `forge_k8s::mac_node` Google Drive git-bundle egress.

use forge_clients::boot::{FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsConfig, FsOps, FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{EnvPolicy, ProcessOps, ProcessService};
use forge_clients::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::{Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_k8s::mac_node::{
    parse_mappings_txt, register_mac_node, FixedMacClock, MacAssignedPod, MacKubeRequest,
    MacNodeCapacity, MacNodeConfig, MacNodeServer, MacPodOutcome, MacPodPhase, MacPodStatusPatch,
    MacRepoEgressConfig, MemoryMacKubeClient, EGRESS_GOOGLE_DRIVE, LABEL_FORGE_EGRESS,
    LABEL_FORGE_NODE, MAC_NODE_GROUP_ID, MAPPINGS_FILENAME, STAGING_DIRNAME,
};
use forge_k8s::port::NoopSleeper;
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;
use std::sync::Arc;

const FEATURE: &str = include_str!("../features/forge_mac_node_egress.feature");
const HOMELAB_SHA: &str = "2ac697d817193f7350b7e19fe3cded453d66d8b3";
const SOFTWARE_RF_SHA: &str = "484ec859a6ce6e80b45e95f7857773ad0a46c392";

fn sample_mac_config() -> MacNodeConfig {
    MacNodeConfig {
        api_server_url: "https://192.168.4.162:6443".to_string(),
        mac_base_path: PathBuf::from("/Users/leonardo"),
        volume_base_path: PathBuf::from("/Volumes/ForgeSSD"),
        ca_cert_path: PathBuf::from(".config/forge-mac-node/k3s-ca.crt"),
        bearer_token_path: PathBuf::from(".config/forge-mac-node/mac-mini.token"),
        node_name: "mac-mini".to_string(),
        egress_namespace: "mac-egress".to_string(),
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
                remote_url: "git@github.com:roachmaster/homelab.git".to_string(),
                mirror_path: PathBuf::from("ide/mirrors/homelab.git"),
                ssh_deploy_key_path: PathBuf::from(".ssh/forge_mac_egress_homelab_ed25519"),
                known_hosts_path: PathBuf::from(".ssh/known_hosts"),
            },
            MacRepoEgressConfig {
                name: "software-rf".to_string(),
                remote_url: "git@github.com:roachmaster/software-rf.git".to_string(),
                mirror_path: PathBuf::from("ide/mirrors/software-rf.git"),
                ssh_deploy_key_path: PathBuf::from(".ssh/forge_mac_egress_software_rf_ed25519"),
                known_hosts_path: PathBuf::from(".ssh/known_hosts"),
            },
        ],
    }
}

#[derive(Default)]
struct MacNodeWorld {
    config: Option<MacNodeConfig>,
    freeze_err: Option<ValidationError>,
    kube: MemoryMacKubeClient,
    proc: MemoryProcessClient,
    outbox_fs: MemoryFsClient,
    server: Option<MacNodeServer<MemoryMacKubeClient>>,
    baseline_mappings: Vec<u8>,
    cross_node_rejected: bool,
}

impl MacNodeWorld {
    fn build_server(&mut self) {
        let cfg = sample_mac_config();
        let kube = MemoryMacKubeClient::scoped(
            cfg.node_name.clone(),
            cfg.egress_namespace.clone(),
            cfg.lease_namespace.clone(),
        );
        let proc = MemoryProcessClient::new();
        let outbox_fs = MemoryFsClient::with_config(FsConfig::with_root(cfg.resolved_outbox_dir()));
        let host_mem = MemoryFsClient::new();
        for repo in &cfg.repos {
            host_mem.seed_file(
                cfg.resolved_repo_ssh_deploy_key_path(repo),
                b"SSH-DEPLOY-KEY".to_vec(),
            );
            host_mem.seed_file(
                cfg.resolved_repo_known_hosts_path(repo),
                b"github.com ssh-ed25519 AAAA\n".to_vec(),
            );
        }
        let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(host_mem));

        let clients = register_clients(
            FacadeConfig::default()
                .with_process(ProcessCoreMode::memory(proc.clone()))
                .with_fs(FsCoreMode::memory(outbox_fs.clone())),
        )
        .unwrap();
        let mac_group = register_mac_node(cfg.clone()).unwrap();
        let frozen = Registry::new()
            .register(clients)
            .map_err(|r| r.reason().clone())
            .unwrap()
            .register(mac_group)
            .map_err(|r| r.reason().clone())
            .unwrap()
            .freeze()
            .map_err(|f| f.reason().clone())
            .unwrap();
        let (((), facade_factory), mac_factories) = frozen.into_factories();
        let facade = facade_factory.create().unwrap();
        let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(Arc::clone(
            facade.process().unwrap().raw(),
        )));
        let outbox_ops: Arc<dyn FsOps> = Arc::new(FsService::new(Arc::clone(
            facade.fs().unwrap().raw(),
        )));
        let clock = Arc::new(FixedMacClock::new(1_796_739_339));
        let provider = Singleton::new(
            mac_factories
                .server
                .bind(kube.clone(), proc_ops, outbox_ops, host_fs)
                .with_clock(clock)
                .create()
                .unwrap(),
        );
        self.server = Some(provider.acquire().unwrap().clone());
        self.config = Some(cfg);
        self.kube = kube;
        self.proc = proc;
        self.outbox_fs = outbox_fs;
    }
}

fn push_repo_success(proc: &MemoryProcessClient, sha: &str, pack: &[u8]) {
    proc.push_exit(0, b"", b"");
    proc.push_exit(0, format!("{sha}\n").into_bytes(), b"");
    proc.push_exit(0, pack.to_vec(), b"");
    proc.push_exit(0, b"bundle ok\n", b"");
    proc.push_exit(0, format!("{sha} refs/heads/main\n").into_bytes(), b"");
}

fn steps() -> Steps<MacNodeWorld> {
    Steps::new()
        .given(
            "composition can stage Mac node configuration without side effects",
            |w: &mut MacNodeWorld, _| {
                w.config = Some(sample_mac_config());
                Ok(())
            },
        )
        .when(
            "bootstrap freezes Mac node registration without a filesystem client",
            |w: &mut MacNodeWorld, _| {
                let cfg = w.config.clone().unwrap();
                let proc_only = register_clients(
                    FacadeConfig::default()
                        .with_process(ProcessCoreMode::memory(MemoryProcessClient::new())),
                )
                .unwrap();
                let reg = Registry::new()
                    .register(proc_only)
                    .map_err(|r| r.reason().to_string())?
                    .register(register_mac_node(cfg).map_err(|e| e.to_string())?)
                    .map_err(|r| r.reason().to_string())?;
                w.freeze_err = reg.freeze().err().map(|e| e.reason().clone());
                Ok(())
            },
        )
        .then(
            "registry freeze fails with a missing filesystem requirement",
            |w: &mut MacNodeWorld, _| {
                ensure(
                    w.freeze_err
                        == Some(ValidationError::MissingRequirement {
                            group: MAC_NODE_GROUP_ID.to_string(),
                            binding: "forge.clients.fs".to_string(),
                        }),
                    "expected MissingRequirement for forge.clients.fs",
                )
            },
        )
        .given(
            "the Mac node server can claim its tainted node and rooted Drive outbox",
            |w: &mut MacNodeWorld, _| {
                w.build_server();
                Ok(())
            },
        )
        .given(
            "each configured repository needs an explicit Mac-local SSH deploy key",
            |w: &mut MacNodeWorld, _| {
                let cfg = w.config.as_ref().unwrap();
                ensure(
                    cfg.repos
                        .iter()
                        .all(|r| !r.ssh_deploy_key_path.as_os_str().is_empty()),
                    "every repo must carry an explicit ssh_deploy_key_path",
                )
            },
        )
        .when(
            "an assigned Mac egress pod runs alongside a foreign Linux pod",
            |w: &mut MacNodeWorld, _| {
                w.kube.seed_pod(MacAssignedPod {
                    name: "linux-pod".into(),
                    namespace: "mac-egress".into(),
                    uid: "uid-linux".into(),
                    resource_version: "1".into(),
                    node_name: "mission-control".into(),
                    container_name: "worker".into(),
                    phase: MacPodPhase::Pending,
                    deletion_timestamp: None,
                    tolerates_mac_egress: true,
                    requested_repos: vec!["homelab".into()],
                });
                w.kube.seed_pod(MacAssignedPod {
                    name: "mac-egress-job-1".into(),
                    namespace: "mac-egress".into(),
                    uid: "uid-mac-1".into(),
                    resource_version: "2".into(),
                    node_name: "mac-mini".into(),
                    container_name: "egress".into(),
                    phase: MacPodPhase::Pending,
                    deletion_timestamp: None,
                    tolerates_mac_egress: true,
                    requested_repos: Vec::new(),
                });
                push_repo_success(&w.proc, HOMELAB_SHA, b"HOMELAB-BUNDLE-BYTES");
                push_repo_success(&w.proc, SOFTWARE_RF_SHA, b"SOFTWARE-RF-BUNDLE-BYTES");
                w.server
                    .as_ref()
                    .unwrap()
                    .serve_bounded(Some(1), &NoopSleeper)
                    .map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .then(
            "the node advertises Ready with Google Drive egress labels and lease renewal",
            |w: &mut MacNodeWorld, _| {
                let node = w.kube.node("mac-mini").ok_or("missing mac-mini node")?;
                ensure(w.kube.is_node_ready("mac-mini"), "mac-mini must be Ready")?;
                ensure(
                    node.labels.get(LABEL_FORGE_NODE).map(String::as_str) == Some("mac-mini")
                        && node.labels.get(LABEL_FORGE_EGRESS).map(String::as_str)
                            == Some(EGRESS_GOOGLE_DRIVE),
                    "expected forge/node=mac-mini and forge/egress=google-drive labels",
                )?;
                ensure(
                    w.kube.lease("kube-node-lease", "mac-mini").is_some(),
                    "expected active NodeLease in kube-node-lease",
                )
            },
        )
        .then(
            "verified bundles and mappings appear in the outbox while the foreign pod stays untouched",
            |w: &mut MacNodeWorld, _| {
                ensure(
                    w.kube.pod("mac-egress", "linux-pod").unwrap().phase == MacPodPhase::Pending,
                    "foreign pod on mission-control must remain untouched",
                )?;
                ensure(
                    w.kube.pod("mac-egress", "mac-egress-job-1").unwrap().phase
                        == MacPodPhase::Succeeded,
                    "assigned mac-mini pod must succeed",
                )?;
                let first_req = &w.proc.recorded_requests()[0];
                let has_ssh = matches!(
                    &first_req.env,
                    EnvPolicy::Cleared { set, .. } if set.contains_key("GIT_SSH_COMMAND")
                );
                ensure(has_ssh, "fetch must inject explicit GIT_SSH_COMMAND in cleared env")?;

                let fs = FsService::from_io(w.outbox_fs.clone());
                let raw = String::from_utf8(
                    fs.read_bytes(PathBuf::from(MAPPINGS_FILENAME))
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                let rows = parse_mappings_txt(&raw).map_err(|e| e.to_string())?;
                ensure(rows.len() == 2, "expected 2 repositories in mappings.txt")
            },
        )
        .given(
            "the Mac node server can protect an existing Drive outbox baseline",
            |w: &mut MacNodeWorld, _| {
                w.build_server();
                let fs = FsService::from_io(w.outbox_fs.clone());
                let baseline = b"# repo bundle mappings\nhomelab homelab-11111111.bundle 1111111111111111111111111111111111111111 8\n".to_vec();
                fs.write_bytes(PathBuf::from("homelab-11111111.bundle"), b"BASELINE".to_vec())
                    .map_err(|e| e.to_string())?;
                fs.write_bytes(PathBuf::from(MAPPINGS_FILENAME), baseline.clone())
                    .map_err(|e| e.to_string())?;
                w.baseline_mappings = baseline;
                w.server.as_ref().unwrap().startup().map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .when(
            "bundle verification fails during an assigned Mac egress pod run",
            |w: &mut MacNodeWorld, _| {
                w.kube.seed_pod(MacAssignedPod {
                    name: "mac-verify-fail".into(),
                    namespace: "mac-egress".into(),
                    uid: "uid-verify-fail".into(),
                    resource_version: "5".into(),
                    node_name: "mac-mini".into(),
                    container_name: "egress".into(),
                    phase: MacPodPhase::Pending,
                    deletion_timestamp: None,
                    tolerates_mac_egress: true,
                    requested_repos: vec!["homelab".into()],
                });
                w.proc.push_exit(0, b"", b"");
                w.proc
                    .push_exit(0, format!("{HOMELAB_SHA}\n").into_bytes(), b"");
                w.proc.push_exit(0, b"BROKEN-PACK".to_vec(), b"");
                w.proc
                    .push_exit(1, b"", b"fatal: bundle prerequisite commit missing");
                w.server
                    .as_ref()
                    .unwrap()
                    .reconcile_once()
                    .map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .then(
            "the staged bundle is deleted and the existing outbox stays byte-identical",
            |w: &mut MacNodeWorld, _| {
                let fs = FsService::from_io(w.outbox_fs.clone());
                let staged = fs
                    .list_dir(PathBuf::from(STAGING_DIRNAME))
                    .map_err(|e| e.to_string())?;
                ensure(staged.is_empty(), "staged bundle must be deleted on verify failure")?;
                let current_mappings = fs
                    .read_bytes(PathBuf::from(MAPPINGS_FILENAME))
                    .map_err(|e| e.to_string())?;
                ensure(
                    current_mappings == w.baseline_mappings,
                    "mappings.txt must remain byte-identical",
                )
            },
        )
        .then(
            "the pod status transitions to Failed with the verification error reason",
            |w: &mut MacNodeWorld, _| {
                let pod = w.kube.pod("mac-egress", "mac-verify-fail").unwrap();
                ensure(pod.phase == MacPodPhase::Failed, "pod must be Failed")?;
                let last = w.kube.status_patches().pop().unwrap();
                ensure(
                    last.reason() == "VerifyFailed"
                        && last.message().contains("prerequisite commit missing"),
                    "pod status must record VerifyFailed and verify stderr",
                )
            },
        )
        .given(
            "the Mac node server can recover after a lease lapse and mid-flight crash",
            |w: &mut MacNodeWorld, _| {
                w.build_server();
                w.server.as_ref().unwrap().startup().map_err(|e| e.to_string())?;
                w.kube.expire_lease("kube-node-lease", "mac-mini");
                let fs = FsService::from_io(w.outbox_fs.clone());
                fs.write_bytes(PathBuf::from(".staging/partial.part"), b"PART".to_vec())
                    .map_err(|e| e.to_string())?;
                w.kube.seed_pod(MacAssignedPod {
                    name: "interrupted-pod".into(),
                    namespace: "mac-egress".into(),
                    uid: "uid-interrupted".into(),
                    resource_version: "9".into(),
                    node_name: "mac-mini".into(),
                    container_name: "egress".into(),
                    phase: MacPodPhase::Running,
                    deletion_timestamp: None,
                    tolerates_mac_egress: true,
                    requested_repos: vec!["homelab".into()],
                });
                Ok(())
            },
        )
        .when(
            "the server restarts with an orphaned staging artifact and a Running pod",
            |w: &mut MacNodeWorld, _| {
                w.server.as_ref().unwrap().startup().map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .then(
            "the node returns to Ready and the interrupted pod is marked Failed",
            |w: &mut MacNodeWorld, _| {
                ensure(w.kube.is_node_ready("mac-mini"), "node must return to Ready")?;
                let fs = FsService::from_io(w.outbox_fs.clone());
                ensure(
                    !fs.exists(PathBuf::from(".staging/partial.part"))
                        .map_err(|e| e.to_string())?,
                    "orphaned staging artifact must be removed",
                )?;
                ensure(
                    w.kube.pod("mac-egress", "interrupted-pod").unwrap().phase
                        == MacPodPhase::Failed,
                    "interrupted Running pod must be marked Failed, never Succeeded",
                )
            },
        )
        .given(
            "the Mac node credential can act only on its own node and egress namespace",
            |w: &mut MacNodeWorld, _| {
                w.build_server();
                w.kube.seed_pod(MacAssignedPod {
                    name: "mc-pod".into(),
                    namespace: "mac-egress".into(),
                    uid: "uid-mc".into(),
                    resource_version: "12".into(),
                    node_name: "mission-control".into(),
                    container_name: "worker".into(),
                    phase: MacPodPhase::Pending,
                    deletion_timestamp: None,
                    tolerates_mac_egress: true,
                    requested_repos: Vec::new(),
                });
                Ok(())
            },
        )
        .when(
            "a status patch targets a pod assigned to mission-control",
            |w: &mut MacNodeWorld, _| {
                let res = w.kube.execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                    namespace: "mac-egress".into(),
                    name: "mc-pod".into(),
                    uid: "uid-mc".into(),
                    container_name: "worker".into(),
                    outcome: MacPodOutcome::Running {
                        started_at_rfc3339: "2026-12-08T14:15:39Z".into(),
                    },
                }));
                w.cross_node_rejected = res.is_err();
                Ok(())
            },
        )
        .then(
            "the Kubernetes port rejects the cross-node status mutation",
            |w: &mut MacNodeWorld, _| {
                ensure(
                    w.cross_node_rejected,
                    "scoped Mac credential must reject patching pods assigned to mission-control",
                )
            },
        )
}

#[test]
fn bdd_forge_mac_node_egress() {
    let report = verify(FEATURE, &steps()).unwrap_or_else(|e| panic!("BDD failure: {e}"));
    assert_eq!(report.scenarios, 5);
}
