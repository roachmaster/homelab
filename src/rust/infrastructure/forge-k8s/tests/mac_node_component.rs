//! Layer 2 component and independent external-consumer tests for `forge_k8s::mac_node`
//! over `MemoryFsClient` (rooted at `/Volumes/ForgeSSD/ide/bundles`), `MemoryProcessClient`,
//! `MemoryMacKubeClient`, `FixedMacClock`, and `NoopSleeper`.

use forge_clients::boot::{FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsConfig, FsOps, FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessOps, ProcessRequest, ProcessResponse, ProcessService,
};
use forge_clients::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_k8s::error::K8sError;
use forge_k8s::mac_node::{
    parse_mappings_txt, register_mac_node, BundleMappingEntry, FixedMacClock, MacAssignedPod,
    MacEventType, MacKubeRequest, MacKubeResponse, MacNodeCapacity, MacNodeConfig,
    MacNodeLeaseSpec, MacNodeServer, MacPodOutcome, MacPodPhase, MacPodStatusPatch,
    MacRepoEgressConfig, MemoryMacKubeClient, EGRESS_GOOGLE_DRIVE, LABEL_FORGE_EGRESS,
    LABEL_FORGE_NODE, MAC_NODE_GROUP_ID, MAPPINGS_FILENAME, STAGING_DIRNAME,
    TAINT_DEDICATED_EFFECT, TAINT_DEDICATED_KEY, TAINT_DEDICATED_VALUE,
};
use forge_k8s::port::NoopSleeper;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HOMELAB_SHA: &str = "2ac697d817193f7350b7e19fe3cded453d66d8b3";
const SOFTWARE_RF_SHA: &str = "484ec859a6ce6e80b45e95f7857773ad0a46c392";

fn sample_config() -> MacNodeConfig {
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

struct Harness {
    kube: MemoryMacKubeClient,
    proc: MemoryProcessClient,
    outbox_fs: MemoryFsClient,
    clock: Arc<FixedMacClock>,
    server: MacNodeServer<MemoryMacKubeClient>,
}

fn assemble_harness(cfg: MacNodeConfig) -> Harness {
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
            b"PRIVATE-DEPLOY-KEY".to_vec(),
        );
        host_mem.seed_file(
            cfg.resolved_repo_known_hosts_path(repo),
            b"github.com ssh-ed25519 AAAA\n".to_vec(),
        );
    }
    let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(host_mem));

    let clients_group = register_clients(
        FacadeConfig::default()
            .with_process(ProcessCoreMode::memory(proc.clone()))
            .with_fs(FsCoreMode::memory(outbox_fs.clone())),
    )
    .unwrap();
    let mac_group = register_mac_node(cfg).unwrap();

    let frozen = Registry::new()
        .register(clients_group)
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
    let outbox_ops: Arc<dyn FsOps> =
        Arc::new(FsService::new(Arc::clone(facade.fs().unwrap().raw())));

    let clock = Arc::new(FixedMacClock::new(1_796_739_339));
    let server_provider = Singleton::new(
        mac_factories
            .server
            .bind(kube.clone(), proc_ops, outbox_ops, host_fs)
            .with_clock(clock.clone())
            .create()
            .unwrap(),
    );
    let server = server_provider.acquire().unwrap().clone();

    Harness {
        kube,
        proc,
        outbox_fs,
        clock,
        server,
    }
}

fn script_successful_repo_git(proc: &MemoryProcessClient, sha: &str, bundle_bytes: &[u8]) {
    proc.push_exit(0, b"", b""); // git fetch
    proc.push_exit(0, format!("{sha}\n").into_bytes(), b""); // git rev-parse HEAD
    proc.push_exit(0, bundle_bytes.to_vec(), b""); // git bundle create --version=2 - --all
    proc.push_exit(0, b"The bundle records a complete history.\n", b""); // git bundle verify
    proc.push_exit(0, format!("{sha} refs/heads/main\n").into_bytes(), b""); // git bundle list-heads
}

#[test]
fn external_consumer_registers_freezes_acquires_and_rejects_missing_or_duplicate_bindings() {
    let cfg = sample_config();

    // 1. Missing both process and fs bindings fails at Registry::freeze().
    let mac_only = Registry::new()
        .register(register_mac_node(cfg.clone()).unwrap())
        .map_err(|r| r.reason().clone())
        .unwrap();
    assert_eq!(
        mac_only.freeze().unwrap_err().reason().clone(),
        ValidationError::MissingRequirement {
            group: MAC_NODE_GROUP_ID.to_string(),
            binding: "forge.clients.process".to_string(),
        }
    );

    // 2. Providing process without fs still fails at Registry::freeze() for forge.clients.fs.
    let proc_only_clients = register_clients(
        FacadeConfig::default().with_process(ProcessCoreMode::memory(MemoryProcessClient::new())),
    )
    .unwrap();
    let missing_fs = Registry::new()
        .register(proc_only_clients)
        .map_err(|r| r.reason().clone())
        .unwrap()
        .register(register_mac_node(cfg.clone()).unwrap())
        .map_err(|r| r.reason().clone())
        .unwrap();
    assert_eq!(
        missing_fs.freeze().unwrap_err().reason().clone(),
        ValidationError::MissingRequirement {
            group: MAC_NODE_GROUP_ID.to_string(),
            binding: "forge.clients.fs".to_string(),
        }
    );

    // 3. Duplicate registration of forge.k8s.mac_node rejects without overwriting.
    let full_clients = register_clients(
        FacadeConfig::default()
            .with_process(ProcessCoreMode::memory(MemoryProcessClient::new()))
            .with_fs(FsCoreMode::memory(MemoryFsClient::new())),
    )
    .unwrap();
    let reg = Registry::new()
        .register(full_clients)
        .map_err(|r| r.reason().clone())
        .unwrap()
        .register(register_mac_node(cfg.clone()).unwrap())
        .map_err(|r| r.reason().clone())
        .unwrap();
    let dup = reg.register(register_mac_node(cfg).unwrap()).unwrap_err();
    assert!(matches!(
        dup.reason(),
        RegistrationError::DuplicateGroup(g) if g == MAC_NODE_GROUP_ID
    ));
}

#[test]
fn happy_path_registers_node_renews_lease_ignores_foreign_pods_and_atomically_publishes_bundles() {
    let cfg = sample_config();
    let h = assemble_harness(cfg.clone());

    // Pre-seed a superseded old homelab bundle to verify post-mappings cleanup.
    h.outbox_fs.seed_file(
        cfg.resolved_outbox_dir().join("homelab-00000000.bundle"),
        b"OLD-BUNDLE".to_vec(),
    );

    // Seed one foreign pod on mission-control (B3: must be ignored) and one assigned pod on mac-mini.
    h.kube.seed_pod(MacAssignedPod {
        name: "linux-only-pod".into(),
        namespace: "mac-egress".into(),
        uid: "uid-foreign".into(),
        resource_version: "1".into(),
        node_name: "mission-control".into(),
        container_name: "worker".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });
    h.kube.seed_pod(MacAssignedPod {
        name: "mac-egress-refresh-1".into(),
        namespace: "mac-egress".into(),
        uid: "uid-mac-refresh-1".into(),
        resource_version: "2".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: Vec::new(), // Empty runs all configured repos.
    });

    script_successful_repo_git(&h.proc, HOMELAB_SHA, b"PACK-HOMELAB-V2");
    script_successful_repo_git(&h.proc, SOFTWARE_RF_SHA, b"PACK-SOFTWARE-RF-V2");

    let (startup, turns) = h.server.serve_bounded(Some(1), &NoopSleeper).unwrap();
    assert_eq!(startup.node_name, "mac-mini");
    assert!(startup.interrupted_pods_failed.is_empty());
    assert!(h.kube.is_node_ready("mac-mini"));

    // B1: Node labels and taint verified.
    let node = h.kube.node("mac-mini").expect("mac-mini Node registered");
    assert_eq!(
        node.labels.get(LABEL_FORGE_NODE).map(String::as_str),
        Some("mac-mini")
    );
    assert_eq!(
        node.labels.get(LABEL_FORGE_EGRESS).map(String::as_str),
        Some(EGRESS_GOOGLE_DRIVE)
    );
    assert_eq!(node.taint.key, TAINT_DEDICATED_KEY);
    assert_eq!(node.taint.value, TAINT_DEDICATED_VALUE);
    assert_eq!(node.taint.effect, TAINT_DEDICATED_EFFECT);

    // B2: NodeLease renewed in kube-node-lease.
    let lease = h
        .kube
        .lease("kube-node-lease", "mac-mini")
        .expect("NodeLease renewed");
    assert_eq!(lease.holder_identity, "mac-mini");
    assert_eq!(lease.lease_duration_secs, 40);

    // B3: Foreign pod on mission-control untouched.
    assert_eq!(
        h.kube.pod("mac-egress", "linux-only-pod").unwrap().phase,
        MacPodPhase::Pending
    );

    // B5: Assigned pod transitioned Pending -> Running -> Succeeded with Started & Completed Events.
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].processed_pods.len(), 1);
    assert_eq!(
        turns[0].processed_pods[0].final_phase,
        MacPodPhase::Succeeded
    );
    let patches = h.kube.status_patches();
    assert_eq!(patches.len(), 2);
    assert!(matches!(patches[0].outcome, MacPodOutcome::Running { .. }));
    assert!(matches!(
        patches[1].outcome,
        MacPodOutcome::Succeeded { .. }
    ));
    let events = h.kube.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].reason, "Started");
    assert_eq!(events[0].event_type, MacEventType::Normal);
    assert_eq!(events[1].reason, "Completed");

    // B6 + A2: ProcessRequest environment hygiene & per-repo SSH deploy key verified.
    let git_calls = h.proc.recorded_requests();
    assert_eq!(git_calls.len(), 10);
    // Explicit safe.directory passed per repo_dir on both mirror and quarantine git invocations.
    assert_eq!(
        &git_calls[0].argv[..6],
        [
            "/usr/bin/git",
            "-c",
            "safe.directory=/Volumes/ForgeSSD/ide/mirrors/homelab.git",
            "--no-optional-locks",
            "-C",
            "/Volumes/ForgeSSD/ide/mirrors/homelab.git",
        ]
    );
    // Call 0 = homelab fetch (carries homelab deploy key in cleared env).
    match &git_calls[0].env {
        EnvPolicy::Cleared { retain, set } => {
            assert!(retain.is_empty());
            let ssh_cmd = set
                .get("GIT_SSH_COMMAND")
                .expect("GIT_SSH_COMMAND set on fetch");
            assert!(ssh_cmd.contains("/Users/leonardo/.ssh/forge_mac_egress_homelab_ed25519"));
            assert!(ssh_cmd.contains("IdentitiesOnly=yes"));
        }
        other => panic!("expected cleared env, got {other:?}"),
    }
    // Call 2 = homelab bundle create (does NOT carry GIT_SSH_COMMAND).
    match &git_calls[2].env {
        EnvPolicy::Cleared { set, .. } => assert!(!set.contains_key("GIT_SSH_COMMAND")),
        other => panic!("expected cleared env, got {other:?}"),
    }
    // Call 3 = homelab bundle verify runs in isolated quarantine_dir, not mirror_path!
    assert_eq!(
        &git_calls[3].argv[..6],
        [
            "/usr/bin/git",
            "-c",
            "safe.directory=/Volumes/ForgeSSD/ide/quarantine/empty-verify.git",
            "--no-optional-locks",
            "-C",
            "/Volumes/ForgeSSD/ide/quarantine/empty-verify.git",
        ]
    );

    // B7: Outbox holds verified bundles + mappings.txt updated last; superseded old bundle pruned.
    let outbox_ops = FsService::from_io(h.outbox_fs.clone());
    assert!(!outbox_ops
        .exists(PathBuf::from("homelab-00000000.bundle"))
        .unwrap());
    assert_eq!(
        outbox_ops
            .read_bytes(PathBuf::from("homelab-2ac697d8.bundle"))
            .unwrap(),
        b"PACK-HOMELAB-V2"
    );
    assert_eq!(
        outbox_ops
            .read_bytes(PathBuf::from("software-rf-484ec859.bundle"))
            .unwrap(),
        b"PACK-SOFTWARE-RF-V2"
    );
    let mappings_raw = String::from_utf8(
        outbox_ops
            .read_bytes(PathBuf::from(MAPPINGS_FILENAME))
            .unwrap(),
    )
    .unwrap();
    let parsed_mappings = parse_mappings_txt(&mappings_raw).unwrap();
    assert_eq!(
        parsed_mappings,
        vec![
            BundleMappingEntry {
                repo: "homelab".into(),
                bundle: "homelab-2ac697d8.bundle".into(),
                head_sha: HOMELAB_SHA.into(),
                bytes: 15,
            },
            BundleMappingEntry {
                repo: "software-rf".into(),
                bundle: "software-rf-484ec859.bundle".into(),
                head_sha: SOFTWARE_RF_SHA.into(),
                bytes: 19,
            },
        ]
    );
}

#[test]
fn fetch_and_verify_failures_leave_outbox_byte_identical_and_record_honest_failure_reasons() {
    let cfg = sample_config();
    let h = assemble_harness(cfg.clone());
    let outbox_ops = FsService::from_io(h.outbox_fs.clone());

    let baseline_mappings = "\
# repo bundle mappings — generated 2026-12-08T00:00:00Z by forge-mac-node
# repo  bundle  head_sha  bytes
homelab homelab-11111111.bundle 1111111111111111111111111111111111111111 12
";
    outbox_ops
        .write_bytes(
            PathBuf::from("homelab-11111111.bundle"),
            b"BASELINE-PACK".to_vec(),
        )
        .unwrap();
    outbox_ops
        .write_bytes(
            PathBuf::from(MAPPINGS_FILENAME),
            baseline_mappings.as_bytes().to_vec(),
        )
        .unwrap();

    h.server.startup().unwrap();

    // Case 1 (B8): Fetch failure -> pod Failed (FetchFailed), outbox byte-identical.
    h.kube.seed_pod(MacAssignedPod {
        name: "pod-fetch-fail".into(),
        namespace: "mac-egress".into(),
        uid: "uid-fetch-fail".into(),
        resource_version: "10".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });
    h.proc
        .push_exit(128, b"", b"Permission denied (publickey).");
    let rep1 = h.server.reconcile_once().unwrap();
    assert_eq!(rep1.processed_pods[0].final_phase, MacPodPhase::Failed);
    assert_eq!(rep1.processed_pods[0].reason, "FetchFailed");
    assert_eq!(
        outbox_ops
            .read_bytes(PathBuf::from(MAPPINGS_FILENAME))
            .unwrap(),
        baseline_mappings.as_bytes()
    );

    // Case 2 (B8): Forced verify failure -> staged bundle deleted, pod Failed with verify output, outbox byte-identical.
    h.kube.seed_pod(MacAssignedPod {
        name: "pod-verify-fail".into(),
        namespace: "mac-egress".into(),
        uid: "uid-verify-fail".into(),
        resource_version: "20".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });
    h.proc.push_exit(0, b"", b""); // git fetch
    h.proc
        .push_exit(0, format!("{HOMELAB_SHA}\n").into_bytes(), b""); // git rev-parse HEAD
    h.proc.push_exit(0, b"CORRUPT-PACK-STREAM".to_vec(), b""); // git bundle create
    h.proc.push_exit(
        1,
        b"",
        b"error: Repository lacks these prerequisite commits: deadbeef",
    ); // git bundle verify fails!

    let rep2 = h.server.reconcile_once().unwrap();
    assert_eq!(rep2.processed_pods[0].final_phase, MacPodPhase::Failed);
    assert_eq!(rep2.processed_pods[0].reason, "VerifyFailed");

    // Verify failure message contains actual git bundle verify stderr.
    let last_patch = h.kube.status_patches().pop().unwrap();
    assert!(last_patch
        .message()
        .contains("Repository lacks these prerequisite commits: deadbeef"));

    // Staged bundle deleted from `.staging/`, new bundle NOT published, baseline outbox byte-identical!
    assert!(outbox_ops
        .list_dir(PathBuf::from(STAGING_DIRNAME))
        .unwrap()
        .is_empty());
    assert!(!outbox_ops
        .exists(PathBuf::from("homelab-2ac697d8.bundle"))
        .unwrap());
    assert_eq!(
        outbox_ops
            .read_bytes(PathBuf::from("homelab-11111111.bundle"))
            .unwrap(),
        b"BASELINE-PACK"
    );
    assert_eq!(
        outbox_ops
            .read_bytes(PathBuf::from(MAPPINGS_FILENAME))
            .unwrap(),
        baseline_mappings.as_bytes()
    );
}

#[test]
fn lease_lapse_restart_recovery_and_scoped_identity_enforce_b2_b8_and_b9() {
    let cfg = sample_config();
    let h = assemble_harness(cfg);
    let outbox_ops = FsService::from_io(h.outbox_fs.clone());

    h.server.startup().unwrap();
    assert!(h.kube.is_node_ready("mac-mini"));

    // Simulate Mac sleep / process kill -> lease lapses -> NotReady (B2).
    h.kube.expire_lease("kube-node-lease", "mac-mini");
    assert!(!h.kube.is_node_ready("mac-mini"));

    // Simulate an interrupted Running pod and an orphaned partial `.staging/orphan.part` file on disk.
    outbox_ops
        .write_bytes(PathBuf::from(".staging/orphan.part"), b"PARTIAL".to_vec())
        .unwrap();
    h.kube.seed_pod(MacAssignedPod {
        name: "pod-in-flight".into(),
        namespace: "mac-egress".into(),
        uid: "uid-in-flight".into(),
        resource_version: "30".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Running,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });

    // Restart server (B8): re-registers Ready, purges `.staging/`, fails interrupted Running pod honestly.
    h.clock.advance_secs(60);
    let restart = h.server.startup().unwrap();
    assert!(h.kube.is_node_ready("mac-mini"));
    assert_eq!(restart.interrupted_pods_failed, vec!["pod-in-flight"]);
    assert!(!outbox_ops
        .exists(PathBuf::from(".staging/orphan.part"))
        .unwrap());
    assert_eq!(
        h.kube.pod("mac-egress", "pod-in-flight").unwrap().phase,
        MacPodPhase::Failed
    );

    // B9: Scoped credential cannot renew another node's lease or patch another node's pod.
    assert!(h
        .kube
        .execute(MacKubeRequest::RenewLease(MacNodeLeaseSpec {
            lease_name: "mission-control".into(),
            lease_namespace: "kube-node-lease".into(),
            holder_identity: "mission-control".into(),
            lease_duration_secs: 40,
            renew_time_micro_rfc3339: "2026-12-08T14:16:39.000000Z".into(),
        }))
        .is_err());

    h.kube.seed_pod(MacAssignedPod {
        name: "mission-control-pod".into(),
        namespace: "mac-egress".into(),
        uid: "uid-mc".into(),
        resource_version: "31".into(),
        node_name: "mission-control".into(),
        container_name: "worker".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: Vec::new(),
    });
    assert!(h
        .kube
        .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
            namespace: "mac-egress".into(),
            name: "mission-control-pod".into(),
            uid: "uid-mc".into(),
            container_name: "worker".into(),
            outcome: MacPodOutcome::Running {
                started_at_rfc3339: "2026-12-08T14:16:39Z".into(),
            },
        }))
        .is_err());
}

#[test]
fn pruning_preserves_prefix_sharing_active_repos_and_keeps_mappings_valid() {
    let mut cfg = sample_config();
    cfg.repos[1] = MacRepoEgressConfig {
        name: "homelab-tools".to_string(),
        remote_url: "git@github.com:roachmaster/homelab-tools.git".to_string(),
        mirror_path: PathBuf::from("ide/mirrors/homelab-tools.git"),
        ssh_deploy_key_path: PathBuf::from(".ssh/forge_mac_egress_homelab_tools_ed25519"),
        known_hosts_path: PathBuf::from(".ssh/known_hosts"),
    };
    let h = assemble_harness(cfg);
    let outbox_ops = FsService::from_io(h.outbox_fs.clone());

    // Pre-populate active homelab-tools bundle + superseded homelab bundle + mappings.txt.
    outbox_ops
        .write_bytes(
            PathBuf::from("homelab-00000000.bundle"),
            b"OLD-HOMELAB".to_vec(),
        )
        .unwrap();
    outbox_ops
        .write_bytes(
            PathBuf::from("homelab-tools-484ec859.bundle"),
            b"ACTIVE-TOOLS-V1".to_vec(),
        )
        .unwrap();
    let initial_mappings = format!(
        "# repo bundle mappings — generated 2026-12-08T00:00:00Z by forge-mac-node\n\
         # repo  bundle  head_sha  bytes\n\
         homelab homelab-00000000.bundle 0000000000000000000000000000000000000000 11\n\
         homelab-tools homelab-tools-484ec859.bundle {SOFTWARE_RF_SHA} 15\n"
    );
    outbox_ops
        .write_bytes(
            PathBuf::from(MAPPINGS_FILENAME),
            initial_mappings.into_bytes(),
        )
        .unwrap();

    h.server.startup().unwrap();

    // 1. Refresh ONLY `homelab`. `homelab-tools-484ec859.bundle` starts with `homelab-`,
    //    so it must NOT be pruned when `homelab` refreshes.
    h.kube.seed_pod(MacAssignedPod {
        name: "pod-refresh-homelab".into(),
        namespace: "mac-egress".into(),
        uid: "uid-homelab-only".into(),
        resource_version: "1".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });
    script_successful_repo_git(&h.proc, HOMELAB_SHA, b"NEW-HOMELAB-V2");
    let rep1 = h.server.reconcile_once().unwrap();
    assert_eq!(rep1.processed_pods[0].final_phase, MacPodPhase::Succeeded);

    assert!(!outbox_ops
        .exists(PathBuf::from("homelab-00000000.bundle"))
        .unwrap());
    assert!(outbox_ops
        .exists(PathBuf::from("homelab-2ac697d8.bundle"))
        .unwrap());
    assert!(outbox_ops
        .exists(PathBuf::from("homelab-tools-484ec859.bundle"))
        .unwrap());

    // 2. Refresh BOTH `homelab` and `homelab-tools` together: both new active bundles remain,
    //    and only superseded `homelab-tools-484ec859.bundle` is pruned.
    let tools_v2_sha = "abcdef1234567890abcdef1234567890abcdef12";
    h.kube.seed_pod(MacAssignedPod {
        name: "pod-refresh-both".into(),
        namespace: "mac-egress".into(),
        uid: "uid-both".into(),
        resource_version: "2".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: Vec::new(),
    });
    script_successful_repo_git(&h.proc, HOMELAB_SHA, b"NEW-HOMELAB-V2");
    script_successful_repo_git(&h.proc, tools_v2_sha, b"ACTIVE-TOOLS-V2");
    let rep2 = h.server.reconcile_once().unwrap();
    assert_eq!(rep2.processed_pods[0].final_phase, MacPodPhase::Succeeded);

    assert!(outbox_ops
        .exists(PathBuf::from("homelab-2ac697d8.bundle"))
        .unwrap());
    assert!(outbox_ops
        .exists(PathBuf::from("homelab-tools-abcdef12.bundle"))
        .unwrap());
    assert!(!outbox_ops
        .exists(PathBuf::from("homelab-tools-484ec859.bundle"))
        .unwrap());

    let raw = String::from_utf8(
        outbox_ops
            .read_bytes(PathBuf::from(MAPPINGS_FILENAME))
            .unwrap(),
    )
    .unwrap();
    let parsed = parse_mappings_txt(&raw).unwrap();
    assert_eq!(parsed.len(), 2);
    for row in &parsed {
        assert!(
            outbox_ops.exists(PathBuf::from(&row.bundle)).unwrap(),
            "mappings.txt entry `{}` must exist in outbox",
            row.bundle
        );
    }
}

struct BlockingFirstFetchProcessIo {
    inner: MemoryProcessClient,
    kube: MemoryMacKubeClient,
    hold_first_fetch: std::sync::atomic::AtomicBool,
}

impl BlockingFirstFetchProcessIo {
    fn new(inner: MemoryProcessClient, kube: MemoryMacKubeClient) -> Self {
        Self {
            inner,
            kube,
            hold_first_fetch: std::sync::atomic::AtomicBool::new(true),
        }
    }
}

impl IoClient for BlockingFirstFetchProcessIo {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let is_fetch = request.argv.iter().any(|a| a == "fetch");
        if is_fetch
            && self
                .hold_first_fetch
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            let baseline_leases = self
                .kube
                .recorded_requests()
                .into_iter()
                .filter(|r| matches!(r, MacKubeRequest::RenewLease(_)))
                .count();
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let current_leases = self
                    .kube
                    .recorded_requests()
                    .into_iter()
                    .filter(|r| matches!(r, MacKubeRequest::RenewLease(_)))
                    .count();
                if current_leases > baseline_leases {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.inner.execute(request)
    }
}

#[test]
fn lease_renews_independently_during_slow_egress_execution() {
    let cfg = sample_config();
    let kube = MemoryMacKubeClient::scoped(
        cfg.node_name.clone(),
        cfg.egress_namespace.clone(),
        cfg.lease_namespace.clone(),
    );
    let mem_proc = MemoryProcessClient::new();
    script_successful_repo_git(&mem_proc, HOMELAB_SHA, b"SLOW-PACK");
    let blocking_proc: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(
        BlockingFirstFetchProcessIo::new(mem_proc, kube.clone()),
    ));
    let outbox_mem = MemoryFsClient::with_config(FsConfig::with_root(cfg.resolved_outbox_dir()));
    let outbox_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(outbox_mem));
    let host_mem = MemoryFsClient::new();
    for repo in &cfg.repos {
        host_mem.seed_file(
            cfg.resolved_repo_ssh_deploy_key_path(repo),
            b"PRIVATE-DEPLOY-KEY".to_vec(),
        );
        host_mem.seed_file(
            cfg.resolved_repo_known_hosts_path(repo),
            b"github.com ssh-ed25519 AAAA\n".to_vec(),
        );
    }
    let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(host_mem));
    let clock = Arc::new(FixedMacClock::new(1_796_739_339));
    let server =
        MacNodeServer::with_clock(cfg, kube.clone(), blocking_proc, outbox_ops, host_fs, clock)
            .with_heartbeat_interval(Duration::from_millis(15));

    server.startup().unwrap();
    kube.seed_pod(MacAssignedPod {
        name: "slow-egress-pod".into(),
        namespace: "mac-egress".into(),
        uid: "uid-slow".into(),
        resource_version: "1".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });

    let report = server.reconcile_once().unwrap();
    assert_eq!(report.processed_pods[0].final_phase, MacPodPhase::Succeeded);

    let requests = kube.recorded_requests();
    let running_idx = requests
        .iter()
        .position(|r| {
            matches!(
                r,
                MacKubeRequest::PatchPodStatus(p) if matches!(p.outcome, MacPodOutcome::Running { .. })
            )
        })
        .expect("expected Running status patch");
    let succeeded_idx = requests
        .iter()
        .position(|r| {
            matches!(
                r,
                MacKubeRequest::PatchPodStatus(p) if matches!(p.outcome, MacPodOutcome::Succeeded { .. })
            )
        })
        .expect("expected Succeeded status patch");
    let mid_flight_renewals = requests[running_idx..succeeded_idx]
        .iter()
        .filter(|r| matches!(r, MacKubeRequest::RenewLease(_)))
        .count();
    assert!(
        mid_flight_renewals >= 1,
        "expected >= 1 independent RenewLease while egress pod was Running, got {mid_flight_renewals}"
    );
}

#[derive(Clone)]
struct FlakyKubeClient {
    inner: MemoryMacKubeClient,
    injected_errors: Arc<Mutex<VecDeque<K8sError>>>,
}

impl IoClient for FlakyKubeClient {
    type Request = MacKubeRequest;
    type Response = MacKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if let Some(err) = self
            .injected_errors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
        {
            return Err(err);
        }
        self.inner.execute(request)
    }
}

#[test]
fn serve_resilient_recovers_from_transient_http_probe_blips_and_fails_closed_on_admission() {
    let cfg = sample_config();
    let base_kube = MemoryMacKubeClient::new();
    let flaky = FlakyKubeClient {
        inner: base_kube.clone(),
        injected_errors: Arc::new(Mutex::new(VecDeque::from([
            K8sError::HttpProbe("transient LAN link down during startup".into()),
            K8sError::HttpProbe("transient K3s API restart during lease renewal".into()),
        ]))),
    };
    let proc = MemoryProcessClient::new();
    let outbox_fs = MemoryFsClient::with_config(FsConfig::with_root(cfg.resolved_outbox_dir()));
    let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    let server = MacNodeServer::with_clock(
        cfg.clone(),
        flaky,
        Arc::new(ProcessService::from_io(proc)),
        Arc::new(FsService::from_io(outbox_fs)),
        host_fs.clone(),
        Arc::new(FixedMacClock::new(1_796_739_339)),
    );

    let (startup, turns) = server.serve_resilient(Some(1), 3, &NoopSleeper).unwrap();
    assert_eq!(startup.node_name, "mac-mini");
    assert_eq!(turns.len(), 1);
    assert!(base_kube.is_node_ready("mac-mini"));

    // Permanent Admission error must NEVER be retried silently.
    let denied_kube = FlakyKubeClient {
        inner: MemoryMacKubeClient::new(),
        injected_errors: Arc::new(Mutex::new(VecDeque::from([K8sError::Admission(
            "403 Forbidden".into(),
        )]))),
    };
    let denied_server = MacNodeServer::new(
        cfg,
        denied_kube,
        Arc::new(ProcessService::from_io(MemoryProcessClient::new())),
        Arc::new(FsService::from_io(MemoryFsClient::new())),
        host_fs,
    );
    let err = denied_server
        .serve_resilient(Some(1), 5, &NoopSleeper)
        .unwrap_err();
    assert!(matches!(err, K8sError::Admission(_)));
}

#[derive(Clone)]
struct FailOnceOnStartedEventKubeClient {
    inner: MemoryMacKubeClient,
    fail_once: Arc<std::sync::atomic::AtomicBool>,
}

impl IoClient for FailOnceOnStartedEventKubeClient {
    type Request = MacKubeRequest;
    type Response = MacKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if matches!(&request, MacKubeRequest::EmitEvent(ev) if ev.reason == "Started")
            && self
                .fail_once
                .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(K8sError::HttpProbe(
                "transient K3s API disconnect after patching Running".into(),
            ));
        }
        self.inner.execute(request)
    }
}

#[test]
fn serve_resilient_recovers_orphaned_running_pod_after_transient_mid_pod_api_blip() {
    let cfg = sample_config();
    let base_kube = MemoryMacKubeClient::scoped(
        cfg.node_name.clone(),
        cfg.egress_namespace.clone(),
        cfg.lease_namespace.clone(),
    );
    base_kube.seed_pod(MacAssignedPod {
        name: "mid-pod-blip".into(),
        namespace: "mac-egress".into(),
        uid: "uid-mid-blip".into(),
        resource_version: "1".into(),
        node_name: "mac-mini".into(),
        container_name: "egress".into(),
        phase: MacPodPhase::Pending,
        deletion_timestamp: None,
        tolerates_mac_egress: true,
        requested_repos: vec!["homelab".into()],
    });
    let flaky = FailOnceOnStartedEventKubeClient {
        inner: base_kube.clone(),
        fail_once: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    let outbox_fs = MemoryFsClient::with_config(FsConfig::with_root(cfg.resolved_outbox_dir()));
    let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    let server = MacNodeServer::with_clock(
        cfg,
        flaky,
        Arc::new(ProcessService::from_io(MemoryProcessClient::new())),
        Arc::new(FsService::from_io(outbox_fs)),
        host_fs,
        Arc::new(FixedMacClock::new(1_796_739_339)),
    );

    let (_startup, turns) = server.serve_resilient(Some(1), 3, &NoopSleeper).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        base_kube.pod("mac-egress", "mid-pod-blip").unwrap().phase,
        MacPodPhase::Failed
    );
    let patches = base_kube.status_patches();
    assert_eq!(patches.len(), 2);
    assert!(matches!(patches[0].outcome, MacPodOutcome::Running { .. }));
    assert!(matches!(
        &patches[1].outcome,
        MacPodOutcome::Failed { reason, .. } if reason == "NodeRestarted"
    ));
}
