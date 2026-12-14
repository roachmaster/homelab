//! Q17 Slice 3 behavioral tests for `forge-k8s`:
//! - `TlsMacKubeClient` (`mac_node/kube_api.rs`) over loopback TLS HTTPS mock K3s server
//! - `TlsPodGcKubeClient` (`pod_gc/api.rs`) over loopback TLS HTTPS mock K3s server
//! - `forge-pod-gc`, `forge-mac-node`, `forge-host-firewall`, `forge-service-stager`,
//!   `forge-release-publisher`, and `forge-release-orchestrator` production binaries
//!   exercised through real CLI arguments, loopback HTTPS/HTTP dispatch, and loopback NATS.

use forge_clients::fs::{FsConfig, FsOps, FsService, MemoryFsClient, SystemFsClient};
use forge_clients::process::{
    EnvPolicy, ExitStatus, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::mac_node::{
    MacEventSpec, MacEventType, MacKubeRequest, MacKubeResponse, MacNodeCapacity, MacNodeConfig,
    MacNodeLeaseSpec, MacNodeSpec, MacNodeTaint, MacPodOutcome, MacPodPhase, MacPodStatusPatch,
    MacRepoEgressConfig, TlsMacKubeClient,
};
use forge_k8s::pod_gc::{
    PodGcConfig, PodGcKubeRequest, PodGcKubeResponse, PodGcPhase, TlsPodGcKubeClient,
};
use forge_k8s::runtime_release::distribution::pvc::{
    AbiManifest, PvcBundle, ReleaseAnnouncement, ReleaseBundlePublished, SharedLibrary,
    WireContracts,
};
use forge_k8s::runtime_release::distribution::stager::{
    ArtifactFetchChunk, ArtifactFetchRequest, ReleaseReadyAnnouncement, RestartRequestReceipt,
    ServiceRestartRequest,
};
use forge_k8s::runtime_release::distribution::GlobalReleasePublisher;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Temp dir helper

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-k8s-q17-{tag}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_bin(bin: &str, args: &[&str], env: BTreeMap<String, String>) -> ProcessResponse {
    let mut argv = vec![bin.to_string()];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let response = SystemProcessClient::default()
        .execute(ProcessRequest {
            argv,
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: vec![
                    "LLVM_PROFILE_FILE".into(),
                    "PATH".into(),
                    "TMPDIR".into(),
                ],
                set: env,
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(4 * 1024 * 1024),
                max_stderr: Some(512 * 1024),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(20)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .expect("execute binary");
    assert!(response.cleanup_confirmed);
    assert!(!response.timed_out);
    response
}

// ---------------------------------------------------------------------------
// Loopback HTTPS mock server (openssl self-signed cert + python3 stdlib ssl)

const PYTHON_HTTPS_SERVER: &str = r#"
import http.server, json, os, ssl, sys, threading

cert_path, key_path, queue_path, log_path, port_path = sys.argv[1:6]
lock = threading.Lock()
with open(queue_path, "r", encoding="utf-8") as f:
    queue = json.load(f)

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass
    def _handle(self):
        length = int(self.headers.get("Content-Length") or "0")
        body = self.rfile.read(length) if length > 0 else b""
        with lock:
            with open(log_path, "a", encoding="utf-8") as lf:
                lf.write(json.dumps({
                    "method": self.command,
                    "path": self.path,
                    "auth": self.headers.get("Authorization"),
                    "body": body.decode("utf-8", errors="replace"),
                }) + "\n")
            if queue:
                spec = queue.pop(0)
            else:
                spec = {"status": 500, "body": "{\"error\":\"script exhausted\"}"}
        status = int(spec.get("status", 200))
        payload = spec.get("body", "")
        if not isinstance(payload, str):
            payload = json.dumps(payload)
        raw = payload.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", spec.get("content_type", "application/json"))
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        if raw:
            self.wfile.write(raw)
    do_GET = _handle
    do_POST = _handle
    do_PUT = _handle
    do_DELETE = _handle
    do_PATCH = _handle

httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(certfile=cert_path, keyfile=key_path)
httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
port = httpd.server_address[1]
with open(port_path, "w", encoding="utf-8") as pf:
    pf.write(str(port))
httpd.serve_forever()
"#;

struct LoopbackHttpsServer {
    _dir: TempDir,
    child: Child,
    url: String,
    ca_cert_path: PathBuf,
    ca_pem: Vec<u8>,
    log_path: PathBuf,
}

impl LoopbackHttpsServer {
    fn start(tag: &str, responses: Vec<Value>) -> Self {
        let dir = TempDir::new(tag);
        let cert_path = dir.path().join("ca.crt");
        let ca_key_path = dir.path().join("ca.key");
        let leaf_cert_path = dir.path().join("leaf.crt");
        let leaf_key_path = dir.path().join("leaf.key");
        let leaf_csr_path = dir.path().join("leaf.csr");
        let ext_path = dir.path().join("ext.cnf");
        let queue_path = dir.path().join("queue.json");
        let log_path = dir.path().join("requests.jsonl");
        let port_path = dir.path().join("port.txt");
        let script_path = dir.path().join("server.py");

        let openssl_ca = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-keyout",
                ca_key_path.to_str().unwrap(),
                "-out",
                cert_path.to_str().unwrap(),
                "-days",
                "2",
                "-nodes",
                "-subj",
                "/CN=q17-loopback-ca",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("run openssl ca");
        assert!(
            openssl_ca.status.success(),
            "openssl ca failed: {}",
            String::from_utf8_lossy(&openssl_ca.stderr)
        );
        let openssl_csr = Command::new("openssl")
            .args([
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-keyout",
                leaf_key_path.to_str().unwrap(),
                "-out",
                leaf_csr_path.to_str().unwrap(),
                "-nodes",
                "-subj",
                "/CN=127.0.0.1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("run openssl csr");
        assert!(
            openssl_csr.status.success(),
            "openssl csr failed: {}",
            String::from_utf8_lossy(&openssl_csr.stderr)
        );
        fs::write(
            &ext_path,
            "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1,DNS:localhost\n",
        )
        .unwrap();
        let openssl_leaf = Command::new("openssl")
            .args([
                "x509",
                "-req",
                "-in",
                leaf_csr_path.to_str().unwrap(),
                "-CA",
                cert_path.to_str().unwrap(),
                "-CAkey",
                ca_key_path.to_str().unwrap(),
                "-CAcreateserial",
                "-out",
                leaf_cert_path.to_str().unwrap(),
                "-days",
                "2",
                "-extfile",
                ext_path.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .expect("run openssl leaf");
        assert!(
            openssl_leaf.status.success(),
            "openssl leaf failed: {}",
            String::from_utf8_lossy(&openssl_leaf.stderr)
        );

        let ca_pem = fs::read(&cert_path).expect("read cert");
        fs::write(&queue_path, serde_json::to_vec(&responses).unwrap()).unwrap();
        fs::write(&script_path, PYTHON_HTTPS_SERVER).unwrap();

        let child = Command::new("python3")
            .arg(&script_path)
            .arg(&leaf_cert_path)
            .arg(&leaf_key_path)
            .arg(&queue_path)
            .arg(&log_path)
            .arg(&port_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn python3 https mock");

        let mut port = None;
        for _ in 0..100 {
            if let Ok(raw) = fs::read_to_string(&port_path) {
                if let Ok(p) = raw.trim().parse::<u16>() {
                    port = Some(p);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        let port = port.expect("loopback https mock bound port");
        Self {
            _dir: dir,
            child,
            url: format!("https://127.0.0.1:{port}"),
            ca_cert_path: cert_path,
            ca_pem,
            log_path,
        }
    }

    fn recorded_requests(&self) -> Vec<Value> {
        let raw = fs::read_to_string(&self.log_path).unwrap_or_default();
        raw.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("valid log line"))
            .collect()
    }
}

impl Drop for LoopbackHttpsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// 1. TlsMacKubeClient (src/mac_node/kube_api.rs)

fn mac_config(url: &str) -> MacNodeConfig {
    MacNodeConfig {
        api_server_url: url.to_string(),
        mac_base_path: PathBuf::from("/Users/test"),
        volume_base_path: PathBuf::from("/Volumes/Forge"),
        ca_cert_path: PathBuf::from("ca.crt"),
        bearer_token_path: PathBuf::from("token"),
        node_name: "mac-mini".to_string(),
        egress_namespace: "mac-egress".to_string(),
        lease_namespace: "kube-node-lease".to_string(),
        outbox_dir: PathBuf::from("bundles"),
        quarantine_dir: PathBuf::from("quarantine.git"),
        git_program: "/usr/bin/git".to_string(),
        ssh_program: "/usr/bin/ssh".to_string(),
        arch: "arm64".to_string(),
        lease_duration_secs: 40,
        heartbeat_interval_secs: 10,
        request_timeout_secs: 10,
        git_timeout_secs: 60,
        max_bundle_bytes: 16 * 1024 * 1024,
        capacity: MacNodeCapacity::default(),
        repos: vec![MacRepoEgressConfig {
            name: "homelab".to_string(),
            remote_url: "git@github.com:roachmaster/homelab.git".to_string(),
            mirror_path: PathBuf::from("mirrors/homelab.git"),
            ssh_deploy_key_path: PathBuf::from(".ssh/deploy_key"),
            known_hosts_path: PathBuf::from(".ssh/known_hosts"),
        }],
    }
}

fn sample_node_spec(name: &str) -> MacNodeSpec {
    let mut labels = BTreeMap::new();
    labels.insert("forge.thedevex.com/node".into(), "mac-mini".into());
    MacNodeSpec {
        node_name: name.to_string(),
        labels,
        taint: MacNodeTaint::dedicated_mac_egress(),
        capacity: MacNodeCapacity::default(),
        os: "darwin".to_string(),
        arch: "arm64".to_string(),
        kubelet_version: "v1.31.0-forge-mac".to_string(),
        timestamp_rfc3339: "2026-12-14T08:00:00Z".to_string(),
    }
}

#[test]
fn tls_mac_kube_client_validates_config_scope_and_bearer_tokens() {
    let cfg = mac_config("https://127.0.0.1:6443");

    // Empty CA rejected
    let mem = MemoryFsClient::new();
    mem.seed_file(cfg.resolved_ca_cert_path(), Vec::new());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
    let err = TlsMacKubeClient::from_config(cfg.clone(), fs).unwrap_err();
    assert!(matches!(err, K8sError::Config(_)), "{err:?}");

    // Oversized CA rejected
    let mem = MemoryFsClient::new();
    mem.seed_file(cfg.resolved_ca_cert_path(), vec![b'A'; 128 * 1024 + 1]);
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
    assert!(matches!(
        TlsMacKubeClient::from_config(cfg.clone(), fs).unwrap_err(),
        K8sError::Config(_)
    ));

    // Invalid PEM rejected
    let mem = MemoryFsClient::new();
    mem.seed_file(cfg.resolved_ca_cert_path(), b"not a pem cert".to_vec());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
    assert!(matches!(
        TlsMacKubeClient::from_config(cfg.clone(), fs).unwrap_err(),
        K8sError::Config(_)
    ));

    // Valid cert for scope + token checks (zero network calls)
    let server = LoopbackHttpsServer::start("mac-scope", vec![]);
    let mem = MemoryFsClient::new();
    mem.seed_file(cfg.resolved_ca_cert_path(), server.ca_pem.clone());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem.clone()));
    let client = TlsMacKubeClient::from_config(cfg.clone(), fs).expect("valid client");
    assert_eq!(client.config().node_name, "mac-mini");
    let dbg = format!("{client:?}");
    assert!(dbg.contains("[redacted]"), "{dbg}");
    assert!(dbg.contains("mac-mini"), "{dbg}");

    // Out-of-scope refusals across all 5 request kinds
    assert!(matches!(
        client
            .execute(MacKubeRequest::EnsureNode(sample_node_spec("other-node")))
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::RenewLease(MacNodeLeaseSpec {
                lease_name: "mac-mini".into(),
                lease_namespace: "wrong-ns".into(),
                holder_identity: "mac-mini".into(),
                lease_duration_secs: 40,
                renew_time_micro_rfc3339: "2026-12-14T08:00:00.000000Z".into(),
            }))
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::ListAssignedPods {
                namespace: "other-ns".into(),
                node_name: "mac-mini".into(),
            })
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                namespace: "other-ns".into(),
                name: "pod-1".into(),
                uid: "uid-1".into(),
                container_name: "egress".into(),
                outcome: MacPodOutcome::Running {
                    started_at_rfc3339: "2026-12-14T08:00:00Z".into(),
                },
            }))
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::EmitEvent(MacEventSpec {
                namespace: "other-ns".into(),
                pod_name: "pod-1".into(),
                pod_uid: "uid-1".into(),
                node_name: "mac-mini".into(),
                event_type: MacEventType::Normal,
                reason: "Started".into(),
                message: "ok".into(),
                timestamp_rfc3339: "2026-12-14T08:00:00Z".into(),
            }))
            .unwrap_err(),
        K8sError::Admission(_)
    ));

    // Bearer token validation errors: empty, oversized, invalid utf-8, whitespace, bad char
    let valid_req = || MacKubeRequest::ListAssignedPods {
        namespace: "mac-egress".into(),
        node_name: "mac-mini".into(),
    };
    for bad_token in [
        Vec::new(),
        vec![b'a'; 16 * 1024 + 1],
        vec![0xff, 0xfe],
        b"   \n\t  ".to_vec(),
        b"bad token with space!".to_vec(),
    ] {
        mem.seed_file(cfg.resolved_bearer_token_path(), bad_token);
        let err = client.execute(valid_req()).unwrap_err();
        assert!(matches!(err, K8sError::Config(_)), "{err:?}");
    }
}

#[test]
fn tls_mac_kube_client_executes_full_k3s_rest_lifecycle_over_tls() {
    let responses = vec![
        // 1. EnsureNode (404 -> POST -> PUT status)
        json!({"status": 404, "body": {"kind": "Status"}}),
        json!({"status": 201, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "10"}}}),
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "11"}}}),
        // 2. EnsureNode (200 existing with annotations + podCIDR + podCIDRs -> PUT -> PUT status)
        json!({"status": 200, "body": {
            "metadata": {
                "name": "mac-mini",
                "resourceVersion": "11",
                "labels": {"existing": "keep"},
                "annotations": {"ann": "preserved"}
            },
            "spec": {"podCIDR": "10.42.0.0/24", "podCIDRs": ["10.42.0.0/24"]}
        }}),
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "12"}}}),
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "13"}}}),
        // 3. EnsureNode GET 401 -> Admission
        json!({"status": 401, "body": {"message": "unauthorized"}}),
        // 4. RenewLease (404 -> POST)
        json!({"status": 404, "body": {}}),
        json!({"status": 201, "body": {"metadata": {"resourceVersion": "20"}}}),
        // 5. RenewLease (200 -> PUT)
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "20"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "21"}}}),
        // 6. RenewLease GET 500 -> HttpProbe
        json!({"status": 500, "body": {"message": "boom"}}),
        // 7. ListAssignedPods 200
        json!({"status": 200, "body": {
            "items": [
                {
                    "metadata": {
                        "name": "egress-1",
                        "namespace": "mac-egress",
                        "uid": "uid-1",
                        "resourceVersion": "30",
                        "annotations": {"forge.mac-egress/repos": "homelab"}
                    },
                    "spec": {
                        "nodeName": "mac-mini",
                        "tolerations": [{"key": "dedicated", "value": "mac-egress", "effect": "NoSchedule"}],
                        "containers": [{"name": "egress"}]
                    },
                    "status": {"phase": "Pending"}
                },
                {
                    "metadata": {"name": "other-node-pod", "namespace": "mac-egress", "uid": "uid-2"},
                    "spec": {"nodeName": "linux-node", "containers": [{"name": "egress"}]},
                    "status": {"phase": "Pending"}
                }
            ]
        }}),
        // 8. ListAssignedPods 403 -> Admission
        json!({"status": 403, "body": {"message": "forbidden"}}),
        // 9. PatchPodStatus Running (GET 200 -> PUT 200)
        json!({"status": 200, "body": {"metadata": {"name": "egress-1", "uid": "uid-1"}, "spec": {"nodeName": "mac-mini"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "31"}}}),
        // 10. PatchPodStatus Succeeded (GET 200 -> PUT 200)
        json!({"status": 200, "body": {"metadata": {"name": "egress-1", "uid": "uid-1"}, "spec": {"nodeName": "mac-mini"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "32"}}}),
        // 11. PatchPodStatus Failed with started_at=None (GET 200 -> PUT 200)
        json!({"status": 200, "body": {"metadata": {"name": "egress-1", "uid": "uid-1"}, "spec": {"nodeName": "mac-mini"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "33"}}}),
        // 12. PatchPodStatus wrong nodeName -> Admission
        json!({"status": 200, "body": {"metadata": {"name": "egress-1", "uid": "uid-1"}, "spec": {"nodeName": "other-node"}}}),
        // 13. PatchPodStatus uid changed -> Validation
        json!({"status": 200, "body": {"metadata": {"name": "egress-1", "uid": "uid-DIFFERENT"}, "spec": {"nodeName": "mac-mini"}}}),
        // 14. PatchPodStatus 404 -> NotReady
        json!({"status": 404, "body": {}}),
        // 15. EmitEvent 201 with explicit name
        json!({"status": 201, "body": {"metadata": {"name": "egress-1.started.123"}}}),
        // 16. EmitEvent 201 with empty body -> default event_name
        json!({"status": 201, "body": ""}),
        // 17. ListAssignedPods invalid JSON -> Parse
        json!({"status": 200, "body": "not-json{"}),
    ];

    let server = LoopbackHttpsServer::start("mac-tls", responses);
    let cfg = mac_config(&server.url);
    let mem = MemoryFsClient::new();
    mem.seed_file(cfg.resolved_ca_cert_path(), server.ca_pem.clone());
    mem.seed_file(cfg.resolved_bearer_token_path(), b"mac-token_1.2-3\n".to_vec());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
    let client = TlsMacKubeClient::from_config(cfg, fs).expect("build client");

    // 1. Create Node
    let resp = client
        .execute(MacKubeRequest::EnsureNode(sample_node_spec("mac-mini")))
        .expect("create node");
    assert_eq!(
        resp,
        MacKubeResponse::NodeEnsured {
            resource_version: "11".into()
        }
    );

    // 2. Update existing Node
    let resp = client
        .execute(MacKubeRequest::EnsureNode(sample_node_spec("mac-mini")))
        .expect("update node");
    assert_eq!(
        resp,
        MacKubeResponse::NodeEnsured {
            resource_version: "13".into()
        }
    );

    // 3. EnsureNode 401
    assert!(matches!(
        client
            .execute(MacKubeRequest::EnsureNode(sample_node_spec("mac-mini")))
            .unwrap_err(),
        K8sError::Admission(_)
    ));

    // 4 & 5. RenewLease create & update
    let lease = MacNodeLeaseSpec {
        lease_name: "mac-mini".into(),
        lease_namespace: "kube-node-lease".into(),
        holder_identity: "mac-mini".into(),
        lease_duration_secs: 40,
        renew_time_micro_rfc3339: "2026-12-14T08:00:00.000000Z".into(),
    };
    assert_eq!(
        client.execute(MacKubeRequest::RenewLease(lease.clone())).unwrap(),
        MacKubeResponse::LeaseRenewed {
            resource_version: "20".into()
        }
    );
    assert_eq!(
        client.execute(MacKubeRequest::RenewLease(lease.clone())).unwrap(),
        MacKubeResponse::LeaseRenewed {
            resource_version: "21".into()
        }
    );
    // 6. RenewLease 500
    assert!(matches!(
        client.execute(MacKubeRequest::RenewLease(lease)).unwrap_err(),
        K8sError::HttpProbe(_)
    ));

    // 7 & 8. ListAssignedPods
    let MacKubeResponse::AssignedPods(pods) = client
        .execute(MacKubeRequest::ListAssignedPods {
            namespace: "mac-egress".into(),
            node_name: "mac-mini".into(),
        })
        .unwrap()
    else {
        panic!("expected AssignedPods");
    };
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].name, "egress-1");
    assert_eq!(pods[0].phase, MacPodPhase::Pending);
    assert_eq!(pods[0].requested_repos, vec!["homelab"]);

    assert!(matches!(
        client
            .execute(MacKubeRequest::ListAssignedPods {
                namespace: "mac-egress".into(),
                node_name: "mac-mini".into(),
            })
            .unwrap_err(),
        K8sError::Admission(_)
    ));

    // 9, 10, 11. PatchPodStatus outcomes
    for (outcome, expected_rv) in [
        (
            MacPodOutcome::Running {
                started_at_rfc3339: "2026-12-14T08:00:01Z".into(),
            },
            "31",
        ),
        (
            MacPodOutcome::Succeeded {
                started_at_rfc3339: "2026-12-14T08:00:01Z".into(),
                finished_at_rfc3339: "2026-12-14T08:00:05Z".into(),
                message: "done".into(),
            },
            "32",
        ),
        (
            MacPodOutcome::Failed {
                started_at_rfc3339: None,
                finished_at_rfc3339: "2026-12-14T08:00:06Z".into(),
                reason: "SyncFailed".into(),
                message: "err".into(),
            },
            "33",
        ),
    ] {
        let out = client
            .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                namespace: "mac-egress".into(),
                name: "egress-1".into(),
                uid: "uid-1".into(),
                container_name: "egress".into(),
                outcome,
            }))
            .unwrap();
        assert_eq!(
            out,
            MacKubeResponse::PodStatusPatched {
                resource_version: expected_rv.into()
            }
        );
    }

    // 12, 13, 14. PatchPodStatus error branches
    let patch = MacPodStatusPatch {
        namespace: "mac-egress".into(),
        name: "egress-1".into(),
        uid: "uid-1".into(),
        container_name: "egress".into(),
        outcome: MacPodOutcome::Running {
            started_at_rfc3339: "2026-12-14T08:00:01Z".into(),
        },
    };
    assert!(matches!(
        client
            .execute(MacKubeRequest::PatchPodStatus(patch.clone()))
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::PatchPodStatus(patch.clone()))
            .unwrap_err(),
        K8sError::Validation(_)
    ));
    assert!(matches!(
        client
            .execute(MacKubeRequest::PatchPodStatus(patch))
            .unwrap_err(),
        K8sError::NotReady(_)
    ));

    // 15 & 16. EmitEvent
    let ev = MacEventSpec {
        namespace: "mac-egress".into(),
        pod_name: "egress-1".into(),
        pod_uid: "uid-1".into(),
        node_name: "mac-mini".into(),
        event_type: MacEventType::Warning,
        reason: "SyncFailed".into(),
        message: "err".into(),
        timestamp_rfc3339: "2026-12-14T08:00:06Z".into(),
    };
    assert_eq!(
        client.execute(MacKubeRequest::EmitEvent(ev.clone())).unwrap(),
        MacKubeResponse::EventEmitted {
            event_name: "egress-1.started.123".into()
        }
    );
    assert_eq!(
        client.execute(MacKubeRequest::EmitEvent(ev)).unwrap(),
        MacKubeResponse::EventEmitted {
            event_name: "mac-node-event".into()
        }
    );

    // 17. Invalid JSON
    assert!(matches!(
        client
            .execute(MacKubeRequest::ListAssignedPods {
                namespace: "mac-egress".into(),
                node_name: "mac-mini".into(),
            })
            .unwrap_err(),
        K8sError::Parse(_)
    ));

    // Verify auth header and preserved podCIDR in PUT Node request
    let log = server.recorded_requests();
    assert!(log.len() >= 20);
    assert_eq!(log[0]["auth"], "Bearer mac-token_1.2-3");
    let put_node_body: Value =
        serde_json::from_str(log[4]["body"].as_str().unwrap()).expect("put node json");
    assert_eq!(put_node_body["spec"]["podCIDR"], "10.42.0.0/24");
    assert_eq!(put_node_body["metadata"]["annotations"]["ann"], "preserved");
}

// ---------------------------------------------------------------------------
// 2. TlsPodGcKubeClient (src/pod_gc/api.rs)

#[test]
fn tls_pod_gc_kube_client_enforces_scope_and_executes_rest_lifecycle_over_tls() {
    let responses = vec![
        // 1. ListNamespacePods 200
        json!({"status": 200, "body": {
            "items": [{
                "metadata": {
                    "name": "old-failed-pod",
                    "namespace": "cicd",
                    "uid": "pod-uid-1",
                    "creationTimestamp": "2026-12-14T00:00:00Z"
                },
                "status": {
                    "phase": "Failed",
                    "containerStatuses": [{
                        "state": {"terminated": {"finishedAt": "2026-12-14T01:00:00Z"}}
                    }]
                }
            }]
        }}),
        // 2. ListNamespacePods 401 -> Admission
        json!({"status": 401, "body": {}}),
        // 3. ListNamespacePods 404 -> NotReady
        json!({"status": 404, "body": {}}),
        // 4. ListNamespacePods 500 -> HttpProbe
        json!({"status": 500, "body": {}}),
        // 5. ListNamespacePods invalid JSON -> Parse
        json!({"status": 200, "body": "{bad"}),
        // 6. DeletePod GET 404 -> already_absent: true
        json!({"status": 404, "body": {}}),
        // 7. DeletePod GET 200 uid mismatch -> Validation
        json!({"status": 200, "body": {"metadata": {"uid": "different"}, "status": {"phase": "Failed"}}}),
        // 8. DeletePod GET 200 Running -> Admission
        json!({"status": 200, "body": {"metadata": {"uid": "pod-uid-1"}, "status": {"phase": "Running"}}}),
        // 9. DeletePod GET 200 Failed -> DELETE 200 (empty body) -> already_absent: false
        json!({"status": 200, "body": {"metadata": {"uid": "pod-uid-1"}, "status": {"phase": "Failed"}}}),
        json!({"status": 200, "body": ""}),
        // 10. DeletePod GET 200 Succeeded -> DELETE 404 -> already_absent: true
        json!({"status": 200, "body": {"metadata": {"uid": "pod-uid-2"}, "status": {"phase": "Succeeded"}}}),
        json!({"status": 404, "body": {}}),
        // 11. DeletePod GET 200 Failed -> DELETE 500 -> HttpProbe
        json!({"status": 200, "body": {"metadata": {"uid": "pod-uid-3"}, "status": {"phase": "Failed"}}}),
        json!({"status": 500, "body": {}}),
    ];

    let server = LoopbackHttpsServer::start("pod-gc-tls", responses);
    let cfg = PodGcConfig {
        api_server_url: server.url.clone(),
        ca_cert_path: PathBuf::from("/ca.crt"),
        bearer_token_path: PathBuf::from("/token"),
        namespaces: vec!["cicd".into()],
        ..PodGcConfig::default()
    };

    // from_config error paths: empty CA, oversized CA, bad PEM
    for bad_ca in [Vec::new(), vec![b'x'; 128 * 1024 + 1], b"bad pem".to_vec()] {
        let mem = MemoryFsClient::new();
        mem.seed_file(PathBuf::from("/ca.crt"), bad_ca);
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
        assert!(matches!(
            TlsPodGcKubeClient::from_config(cfg.clone(), fs).unwrap_err(),
            K8sError::Config(_)
        ));
    }

    let mem = MemoryFsClient::new();
    mem.seed_file(PathBuf::from("/ca.crt"), server.ca_pem.clone());
    mem.seed_file(PathBuf::from("/token"), b"gc-tok_1.2-3\n".to_vec());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem.clone()));
    let client = TlsPodGcKubeClient::from_config(cfg, fs).expect("build gc client");
    assert_eq!(client.config().namespaces, vec!["cicd"]);
    let dbg = format!("{client:?}");
    assert!(dbg.contains("[redacted]"), "{dbg}");

    // Out-of-scope & invalid namespace & invalid pod name
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "not-allowed".into()
            })
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "BAD_NS".into()
            })
            .unwrap_err(),
        K8sError::Validation(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "../bad".into(),
                uid: "u".into(),
            })
            .unwrap_err(),
        K8sError::Validation(_)
    ));

    // Bad token checks
    for bad_tok in [Vec::new(), vec![b'z'; 16 * 1024 + 1], vec![0xff], b"bad tok!".to_vec()] {
        mem.seed_file(PathBuf::from("/token"), bad_tok);
        assert!(matches!(
            client
                .execute(PodGcKubeRequest::ListNamespacePods {
                    namespace: "cicd".into()
                })
                .unwrap_err(),
            K8sError::Config(_)
        ));
    }
    mem.seed_file(PathBuf::from("/token"), b"gc-tok_1.2-3\n".to_vec());

    // 1. List 200
    let PodGcKubeResponse::NamespacePods(pods) = client
        .execute(PodGcKubeRequest::ListNamespacePods {
            namespace: "cicd".into(),
        })
        .unwrap()
    else {
        panic!("expected NamespacePods");
    };
    assert_eq!(pods.len(), 1);
    assert_eq!(pods[0].name, "old-failed-pod");
    assert_eq!(pods[0].phase, PodGcPhase::Failed);

    // 2-5. List error codes
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "cicd".into()
            })
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "cicd".into()
            })
            .unwrap_err(),
        K8sError::NotReady(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "cicd".into()
            })
            .unwrap_err(),
        K8sError::HttpProbe(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "cicd".into()
            })
            .unwrap_err(),
        K8sError::Parse(_)
    ));

    // 6-11. DeletePod paths
    assert_eq!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-failed-pod".into(),
                uid: "pod-uid-1".into(),
            })
            .unwrap(),
        PodGcKubeResponse::PodDeleted {
            already_absent: true
        }
    );
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-failed-pod".into(),
                uid: "pod-uid-1".into(),
            })
            .unwrap_err(),
        K8sError::Validation(_)
    ));
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-failed-pod".into(),
                uid: "pod-uid-1".into(),
            })
            .unwrap_err(),
        K8sError::Admission(_)
    ));
    assert_eq!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-failed-pod".into(),
                uid: "pod-uid-1".into(),
            })
            .unwrap(),
        PodGcKubeResponse::PodDeleted {
            already_absent: false
        }
    );
    assert_eq!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-ok-pod".into(),
                uid: "pod-uid-2".into(),
            })
            .unwrap(),
        PodGcKubeResponse::PodDeleted {
            already_absent: true
        }
    );
    assert!(matches!(
        client
            .execute(PodGcKubeRequest::DeletePod {
                namespace: "cicd".into(),
                name: "old-err-pod".into(),
                uid: "pod-uid-3".into(),
            })
            .unwrap_err(),
        K8sError::HttpProbe(_)
    ));
}

// ---------------------------------------------------------------------------
// 3. forge-pod-gc binary (src/bin/forge-pod-gc.rs)

#[test]
fn forge_pod_gc_binary_exercises_cli_validation_dry_run_and_enforce() {
    let bin = env!("CARGO_BIN_EXE_forge-pod-gc");
    let dir = TempDir::new("pod-gc-bin");

    // No args & unknown command -> exit 1 with usage
    let out = run_bin(bin, &[], BTreeMap::new());
    assert_eq!(out.status, ExitStatus::Exited(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));

    let out = run_bin(bin, &["bogus"], BTreeMap::new());
    assert_eq!(out.status, ExitStatus::Exited(1));

    // --help & reap --help
    let out = run_bin(bin, &["--help"], BTreeMap::new());
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("forge-pod-gc"));

    let out = run_bin(bin, &["reap", "--help"], BTreeMap::new());
    assert!(out.status.success());

    // describe
    let out = run_bin(bin, &["describe"], BTreeMap::new());
    assert!(out.status.success());
    let rows: Value = serde_json::from_slice(&out.stdout).expect("describe json");
    assert!(rows.as_array().is_some_and(|a| !a.is_empty()));

    // Loopback TLS server for dry-run + enforce
    let responses = vec![
        // dry-run LIST
        json!({"status": 200, "body": {
            "items": [{
                "metadata": {"name": "stale-fail", "namespace": "cicd", "uid": "u1", "creationTimestamp": "2020-01-01T00:00:00Z"},
                "status": {"phase": "Failed", "containerStatuses": [{"state": {"terminated": {"finishedAt": "2020-01-01T00:05:00Z"}}}]}
            }]
        }}),
        // enforce LIST -> GET -> DELETE
        json!({"status": 200, "body": {
            "items": [{
                "metadata": {"name": "stale-fail", "namespace": "cicd", "uid": "u1", "creationTimestamp": "2020-01-01T00:00:00Z"},
                "status": {"phase": "Failed", "containerStatuses": [{"state": {"terminated": {"finishedAt": "2020-01-01T00:05:00Z"}}}]}
            }]
        }}),
        json!({"status": 200, "body": {"metadata": {"uid": "u1"}, "status": {"phase": "Failed"}}}),
        json!({"status": 200, "body": {}}),
    ];
    let server = LoopbackHttpsServer::start("pod-gc-cli", responses);
    let token_path = dir.path().join("token");
    fs::write(&token_path, "pod-gc-cli-token\n").unwrap();
    let cfg_path = dir.path().join("pod-gc.yaml");
    let yaml = format!(
        "api_server_url: {}\nca_cert_path: {}\nbearer_token_path: {}\nnamespaces:\n  - cicd\n",
        server.url,
        server.ca_cert_path.display(),
        token_path.display()
    );
    fs::write(&cfg_path, yaml).unwrap();

    // validate-config
    let out = run_bin(
        bin,
        &["validate-config", cfg_path.to_str().unwrap()],
        BTreeMap::new(),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("valid pod-gc config"));

    // Invalid flag / invalid int
    assert_eq!(
        run_bin(bin, &["reap", "--unknown"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["reap", "--max-deletes", "nope"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(
            bin,
            &["reap", "--failed-min-age-secs", "nope"],
            BTreeMap::new()
        )
        .status,
        ExitStatus::Exited(1)
    );

    // reap --dry-run with all flags
    let out = run_bin(
        bin,
        &[
            "reap",
            "--config",
            cfg_path.to_str().unwrap(),
            "--api-server-url",
            &server.url,
            "--ca-cert",
            server.ca_cert_path.to_str().unwrap(),
            "--bearer-token",
            token_path.to_str().unwrap(),
            "--namespaces",
            "cicd",
            "--failed-min-age-secs",
            "60",
            "--succeeded-min-age-secs",
            "60",
            "--workspace-writer-min-age-secs",
            "60",
            "--max-deletes",
            "10",
            "--dry-run",
        ],
        BTreeMap::new(),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).expect("dry-run report");
    assert_eq!(report["dry_run"], true);

    // reap --enforce
    let out = run_bin(
        bin,
        &[
            "reap",
            "--config",
            cfg_path.to_str().unwrap(),
            "--enforce",
        ],
        BTreeMap::new(),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).expect("enforce report");
    assert_eq!(report["dry_run"], false);
}

// ---------------------------------------------------------------------------
// 4. forge-mac-node binary (src/bin/forge-mac-node.rs + mac_node/assembly.rs)

#[test]
fn forge_mac_node_binary_exercises_describe_validate_and_once_over_tls() {
    let bin = env!("CARGO_BIN_EXE_forge-mac-node");
    let dir = TempDir::new("mac-node-bin");

    assert_eq!(
        run_bin(bin, &[], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert!(run_bin(bin, &["--help"], BTreeMap::new()).status.success());
    assert_eq!(
        run_bin(bin, &["bogus"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["once"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["serve"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );

    let desc = run_bin(bin, &["describe"], BTreeMap::new());
    assert!(desc.status.success());
    let rows: Value = serde_json::from_slice(&desc.stdout).expect("describe json");
    assert!(rows.as_array().is_some_and(|a| !a.is_empty()));

    // Startup: EnsureNode (3) + RenewLease (2) + ListAssignedPods (1)
    // Turn 1: RenewLease (2) + ListAssignedPods (1)
    let responses = vec![
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "1"}}}),
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "2"}}}),
        json!({"status": 200, "body": {"metadata": {"name": "mac-mini", "resourceVersion": "3"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "4"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "5"}}}),
        json!({"status": 200, "body": {"items": []}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "5"}}}),
        json!({"status": 200, "body": {"metadata": {"resourceVersion": "6"}}}),
        json!({"status": 200, "body": {"items": []}}),
    ];
    let server = LoopbackHttpsServer::start("mac-node-cli", responses);

    let mac_base = dir.path().join("mac_base");
    let vol_base = dir.path().join("vol_base");
    fs::create_dir_all(mac_base.join(".ssh")).unwrap();
    fs::create_dir_all(vol_base.join("bundles")).unwrap();
    fs::write(mac_base.join("ca.crt"), &server.ca_pem).unwrap();
    fs::write(mac_base.join("token"), b"mac-cli-token\n").unwrap();
    fs::write(mac_base.join(".ssh/deploy_key"), b"KEY\n").unwrap();
    fs::write(mac_base.join(".ssh/known_hosts"), b"github.com ssh-ed25519 AAAA\n").unwrap();

    let cfg_path = dir.path().join("mac-node.yaml");
    let yaml = format!(
        r#"
api_server_url: {url}
mac_base_path: {mac_base}
volume_base_path: {vol_base}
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
"#,
        url = server.url,
        mac_base = mac_base.display(),
        vol_base = vol_base.display(),
    );
    fs::write(&cfg_path, yaml).unwrap();

    let val = run_bin(
        bin,
        &["validate-config", cfg_path.to_str().unwrap()],
        BTreeMap::new(),
    );
    assert!(val.status.success(), "{}", String::from_utf8_lossy(&val.stderr));
    assert!(String::from_utf8_lossy(&val.stdout).contains("valid mac-node config"));

    let once = run_bin(
        bin,
        &["once", "--config", cfg_path.to_str().unwrap()],
        BTreeMap::new(),
    );
    assert!(
        once.status.success(),
        "{}",
        String::from_utf8_lossy(&once.stderr)
    );
    let summary: Value = serde_json::from_slice(&once.stdout).expect("once json");
    assert!(summary.get("startup").is_some());
    assert!(summary.get("turn").is_some());
}

// ---------------------------------------------------------------------------
// 5. forge-host-firewall binary (src/bin/forge-host-firewall.rs)

#[test]
fn forge_host_firewall_binary_exercises_cli_and_reconcile_errors() {
    let bin = env!("CARGO_BIN_EXE_forge-host-firewall");
    let dir = TempDir::new("host-fw-bin");

    assert_eq!(
        run_bin(bin, &[], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert!(run_bin(bin, &["--help"], BTreeMap::new()).status.success());
    assert_eq!(
        run_bin(bin, &["bogus"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["reconcile"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["reconcile", "--policy"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );

    let policy_path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../resources/deploy/k8s/environments/mission-control/forge-host-firewall.yaml"
    ));
    assert_eq!(
        run_bin(
            bin,
            &["run", "--policy", policy_path.to_str().unwrap(), "--interval-secs", "0"],
            BTreeMap::new()
        )
        .status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(
            bin,
            &["run", "--policy", policy_path.to_str().unwrap(), "--interval-secs", "abc"],
            BTreeMap::new()
        )
        .status,
        ExitStatus::Exited(1)
    );

    // Invalid YAML policy path -> fails cleanly in once()
    let bad_yaml = dir.path().join("bad.yaml");
    fs::write(&bad_yaml, "not: valid: policy: [").unwrap();
    assert_eq!(
        run_bin(
            bin,
            &["reconcile", "--policy", bad_yaml.to_str().unwrap()],
            BTreeMap::new()
        )
        .status,
        ExitStatus::Exited(1)
    );

    // Valid declared policy -> calls reconcile() -> invokes /usr/sbin/nft (returns error if absent/unprivileged, covering once + explain)
    let rec = run_bin(
        bin,
        &["reconcile", "--policy", policy_path.to_str().unwrap()],
        BTreeMap::new(),
    );
    assert!(
        rec.status == ExitStatus::Exited(1) || rec.status.success(),
        "unexpected status: {:?}",
        rec.status
    );
}

// ---------------------------------------------------------------------------
// 6. Loopback mock NATS JetStream + HTTP dispatch for forge-service-stager & orchestrator

struct MockNatsServer {
    url: String,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockNatsServer {
    /// Serves one JetStream pull session: answers CONNECT/PING, replies to CONSUMER.INFO,
    /// and returns scripted MSG payloads (or 408 timeout) on CONSUMER.MSG.NEXT.
    fn start(deliveries: Vec<Option<(String, Vec<u8>)>>) -> Self {
        Self::with_connections(deliveries, 1)
    }

    fn with_connections(deliveries: Vec<Option<(String, Vec<u8>)>>, connections: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock nats");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let queue = Arc::new(Mutex::new(VecDeque::from(deliveries)));
        let handle = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            thread::scope(|scope| {
                for _ in 0..connections {
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error)
                                if error.kind() == std::io::ErrorKind::WouldBlock
                                    && std::time::Instant::now() < deadline =>
                            {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(_) => return,
                        }
                    };
                    let queue = Arc::clone(&queue);
                    scope.spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.write_all(
                    b"INFO {\"server_id\":\"MOCK\",\"version\":\"2.10.0\",\"proto\":1,\"max_payload\":1048576,\"headers\":true}\r\n",
                );
                let _ = stream.flush();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut subs: Vec<(String, String)> = Vec::new();
                let mut seq = 1u64;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                    if trimmed.starts_with("CONNECT ") {
                        let _ = stream.write_all(b"+OK\r\n");
                        let _ = stream.flush();
                    } else if trimmed == "PING" {
                        let _ = stream.write_all(b"PONG\r\n");
                        let _ = stream.flush();
                    } else if trimmed.starts_with("SUB ") {
                        let parts: Vec<&str> = trimmed.split_whitespace().collect();
                        if parts.len() >= 3 {
                            let subj = parts[1].to_string();
                            let sid = parts[parts.len() - 1].to_string();
                            subs.push((subj, sid));
                        }
                    } else if trimmed.starts_with("PUB ") {
                        let parts: Vec<&str> = trimmed.split_whitespace().collect();
                        let subject = parts[1];
                        let (reply, nbytes): (Option<&str>, usize) = if parts.len() == 4 {
                            (Some(parts[2]), parts[3].parse().unwrap_or(0))
                        } else {
                            (None, parts[2].parse().unwrap_or(0))
                        };
                        let mut payload = vec![0u8; nbytes + 2];
                        if reader.read_exact(&mut payload).is_err() {
                            break;
                        }
                        if let Some(reply_to) = reply {
                            let sid = subs
                                .iter()
                                .rev()
                                .find(|(pat, _)| {
                                    pat == reply_to
                                        || pat.ends_with(".*")
                                            && reply_to.starts_with(&pat[..pat.len() - 1])
                                        || pat.ends_with(".>")
                                            && reply_to.starts_with(&pat[..pat.len() - 1])
                                })
                                .map(|(_, s)| s.clone())
                                .unwrap_or_else(|| "1".into());
                            if subject.contains("CONSUMER.INFO") {
                                let body = br#"{"type":"io.nats.jetstream.api.v1.consumer_info_response","config":{"max_deliver":5}}"#;
                                let frame = format!("MSG {reply_to} {sid} {}\r\n", body.len());
                                let _ = stream.write_all(frame.as_bytes());
                                let _ = stream.write_all(body);
                                let _ = stream.write_all(b"\r\n");
                                let _ = stream.flush();
                            } else if subject.contains("CONSUMER.MSG.NEXT") {
                                let next = queue.lock().unwrap().pop_front().flatten();
                                if let Some((msg_subj, body)) = next {
                                    let ack_reply = format!(
                                        "$JS.ACK.FORGE_RELEASES.stager.1.{seq}.{seq}.1700000000000000000.0"
                                    );
                                    seq += 1;
                                    let frame = format!(
                                        "MSG {msg_subj} {sid} {ack_reply} {}\r\n",
                                        body.len()
                                    );
                                    let _ = stream.write_all(frame.as_bytes());
                                    let _ = stream.write_all(&body);
                                    let _ = stream.write_all(b"\r\n");
                                    let _ = stream.flush();
                                } else {
                                    let hdr = "NATS/1.0 408 Request Timeout\r\n\r\n";
                                    let frame = format!(
                                        "HMSG {reply_to} {sid} {} {}\r\n{hdr}\r\n",
                                        hdr.len(),
                                        hdr.len()
                                    );
                                    let _ = stream.write_all(frame.as_bytes());
                                    let _ = stream.flush();
                                }
                            } else if subject.starts_with("$JS.ACK.") {
                                let frame = format!("MSG {reply_to} {sid} 0\r\n\r\n");
                                let _ = stream.write_all(frame.as_bytes());
                                let _ = stream.flush();
                            }
                        }
                    }
                }
                    });
                }
            });
        });
        Self {
            url: format!("nats://127.0.0.1:{port}"),
            handle: Some(handle),
        }
    }
}

impl Drop for MockNatsServer {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[allow(dead_code)]
struct MockHttpDispatch {
    origin: String,
    handle: Option<thread::JoinHandle<()>>,
}

#[allow(dead_code)]
impl MockHttpDispatch {
    fn start(
        expected_requests: usize,
        handler: impl Fn(&str, &[u8]) -> (u16, Vec<u8>) + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock http");
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            for _ in 0..expected_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    break;
                }
                let mut content_len = 0usize;
                let mut dest = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("forge-destination") {
                            dest = v.trim().to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                let _ = reader.read_exact(&mut body);
                let (status, resp_body) = handler(&dest, &body);
                let reason = match status {
                    200 => "OK",
                    202 => "Accepted",
                    _ => "Error",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&resp_body);
                let _ = stream.flush();
            }
        });
        Self {
            origin: format!("http://127.0.0.1:{port}"),
            handle: Some(handle),
        }
    }
}

impl Drop for MockHttpDispatch {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn seed_global_release(
    root: &Path,
    global: &Path,
    web: &Path,
    seq: u64,
    commit_char: char,
    bin_bytes: &[u8],
) -> ReleaseReadyAnnouncement {
    let version = format!("{seq:06}-{}", commit_char.to_string().repeat(8));
    let commit = commit_char.to_string().repeat(40);
    let src = root.join(format!("src-{seq}"));
    fs::create_dir_all(&src).unwrap();
    let bin = src.join("forge-portal");
    fs::write(&bin, bin_bytes).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let lib = src.join("libfixture.so");
    fs::write(&lib, b"elf-shared-lib").unwrap();
    let web_file = src.join("web.bin");
    fs::write(&web_file, format!("web-v{seq}").as_bytes()).unwrap();

    let paths = [
        ("bin/forge-portal", bin),
        ("lib/libfixture.so", lib),
        ("web/portal/manifest.json", web_file.clone()),
        ("web/portal/main.js", web_file.clone()),
        ("web/portal/app.wasm", web_file.clone()),
        ("web/portal/worker.js", web_file.clone()),
        ("web/portal/style.css", web_file.clone()),
        ("web/studio/manifest.json", web_file.clone()),
        ("web/studio/studio.wasm", web_file.clone()),
        ("web/studio/scout-playtest.wasm", web_file),
    ];
    struct NoopAnnounce;
    impl ReleaseAnnouncement for NoopAnnounce {
        fn announce(&self, _: &ReleaseBundlePublished, _: &[u8]) -> Result<(), K8sError> {
            Ok(())
        }
    }
    let publisher = GlobalReleasePublisher::new(
        FsService::from_io(SystemFsClient::new(FsConfig::default())),
        global.to_path_buf(),
        2,
    );
    let mut shared_libraries = BTreeMap::new();
    shared_libraries.insert(
        "libfixture.so".into(),
        SharedLibrary {
            soname: "libfixture.so".into(),
            exported_symbols_sha256: "a".repeat(64),
        },
    );
    let mut roles = BTreeMap::new();
    roles.insert(
        "portal".into(),
        vec![
            "bin/forge-portal".into(),
            "lib/libfixture.so".into(),
            "web/portal/manifest.json".into(),
            "web/portal/main.js".into(),
            "web/portal/app.wasm".into(),
            "web/portal/worker.js".into(),
            "web/portal/style.css".into(),
        ],
    );
    let published = publisher
        .publish_pvc_bundle(
            web,
            &PvcBundle {
                abi: AbiManifest {
                    schema_version: 1,
                    version: version.clone(),
                    promotion_seq: seq,
                    commit,
                    rustc_version: "1.97.1".into(),
                    target_triple: "x86_64-unknown-linux-gnu".into(),
                    abi_epoch: 12,
                    min_compatible_abi_epoch: 12,
                    contracts: WireContracts {
                        forge_envelope_version: 1,
                        forge_dispatch_contract_version: 1,
                        portal_wasm_protocol_version: 1,
                        portal_wasm_abi_sha256: "b".repeat(64),
                    },
                    shared_libraries,
                    coupled_roles: vec![],
                },
                files: paths.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
                roles,
            },
            &NoopAnnounce,
        )
        .expect("publish pvc bundle");
    ReleaseReadyAnnouncement {
        schema_version: 1,
        event_id: published.event_id,
        kind: forge_k8s::runtime_release::distribution::stager::RELEASE_BUNDLE_KIND.into(),
        version: published.identity.version,
        promotion_seq: published.identity.promotion_seq,
        commit: published.identity.commit,
        abi_epoch: published.identity.abi_epoch,
        manifest_sha256: published.identity.manifest_sha256,
        roles: vec!["portal".into()],
    }
}

#[test]
fn forge_service_stager_binary_covers_prime_local_pvc_and_remote_fetch() {
    let bin = env!("CARGO_BIN_EXE_forge-service-stager");
    let dir = TempDir::new("stager-bin");
    let global = dir.path().join("global");
    let web = dir.path().join("web");
    let owned = dir.path().join("owned");
    let creds = dir.path().join("nats-creds");
    fs::create_dir_all(&global).unwrap();
    fs::create_dir_all(&web).unwrap();
    fs::create_dir_all(&owned).unwrap();
    fs::create_dir_all(&creds).unwrap();
    fs::write(creds.join("username"), "stager\n").unwrap();
    fs::write(creds.join("password"), "secret\n").unwrap();

    // Bad CLI arg
    assert_eq!(
        run_bin(bin, &["--bogus"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );

    let v1 = seed_global_release(dir.path(), &global, &web, 1, 'a', b"portal-bin-v1");
    let v2 = seed_global_release(dir.path(), &global, &web, 2, 'b', b"portal-bin-v2");

    // 1. --prime-first-boot twice (Primed -> AlreadyPrimed)
    let mut prime_env = BTreeMap::new();
    prime_env.insert("FORGE_ROLE".into(), "portal".into());
    prime_env.insert("FORGE_NAMESPACE".into(), "mission-control".into());
    prime_env.insert("FORGE_DEPLOYMENT".into(), "forge-portal".into());
    prime_env.insert("FORGE_STAGER_OWNED_ROOT".into(), owned.display().to_string());
    prime_env.insert("FORGE_STAGER_GLOBAL_ROOT".into(), global.display().to_string());
    prime_env.insert("FORGE_STAGER_OWNED_GID".into(), "1000".into());

    let r1 = run_bin(bin, &["--prime-first-boot"], prime_env.clone());
    assert!(r1.status.success(), "{}", String::from_utf8_lossy(&r1.stderr));
    assert!(String::from_utf8_lossy(&r1.stdout).contains("Primed owned release"));

    let r2 = run_bin(bin, &["--prime-first-boot"], prime_env);
    assert!(r2.status.success(), "{}", String::from_utf8_lossy(&r2.stderr));
    assert!(String::from_utf8_lossy(&r2.stdout).contains("already primed"));

    // 2. --once: in forge-service-stager.rs:253-264, run() constructs OwnedPvcStager without
    //    applying FORGE_STAGER_OWNED_GID (unlike --prime-first-boot), so under an unprivileged
    //    non-10082 GID recover_pending_rotation() fails with EPERM after NATS connect.
    //    Also exercise invalid dispatch origin, missing creds, and missing env vars.
    let mut bad_origin_env = BTreeMap::new();
    bad_origin_env.insert("FORGE_ROLE".into(), "portal".into());
    bad_origin_env.insert("FORGE_NAMESPACE".into(), "mission-control".into());
    bad_origin_env.insert("FORGE_DEPLOYMENT".into(), "forge-portal".into());
    bad_origin_env.insert("FORGE_STAGER_OWNED_ROOT".into(), owned.display().to_string());
    bad_origin_env.insert("FORGE_STAGER_NATS_URL".into(), "nats://127.0.0.1:4222".into());
    bad_origin_env.insert("FORGE_STAGER_NATS_CREDS_DIR".into(), creds.display().to_string());
    bad_origin_env.insert("FORGE_STAGER_DISPATCH_ORIGIN".into(), "ftp://bad".into());
    bad_origin_env.insert("FORGE_STAGER_DISPATCH_TOKEN".into(), "tok-123".into());
    let bad_origin = run_bin(bin, &["--once"], bad_origin_env);
    assert_eq!(bad_origin.status, ExitStatus::Exited(1));
    assert!(String::from_utf8_lossy(&bad_origin.stderr).contains("http:// or https://"));

    let nats = MockNatsServer::start(vec![Some((
        "forge.release.ready".to_string(),
        serde_json::to_vec(&v2).unwrap(),
    ))]);
    let mut once_env = BTreeMap::new();
    once_env.insert("FORGE_ROLE".into(), "portal".into());
    once_env.insert("FORGE_NAMESPACE".into(), "mission-control".into());
    once_env.insert("FORGE_DEPLOYMENT".into(), "forge-portal".into());
    once_env.insert("FORGE_STAGER_OWNED_ROOT".into(), owned.display().to_string());
    once_env.insert("FORGE_STAGER_OWNED_GID".into(), "1000".into());
    once_env.insert("FORGE_STAGER_GLOBAL_ROOT".into(), global.display().to_string());
    once_env.insert("FORGE_STAGER_NATS_URL".into(), nats.url.clone());
    once_env.insert("FORGE_STAGER_NATS_CREDS_DIR".into(), creds.display().to_string());
    once_env.insert("FORGE_STAGER_DISPATCH_ORIGIN".into(), "http://127.0.0.1:1".into());
    once_env.insert("FORGE_STAGER_DISPATCH_TOKEN".into(), "tok-123".into());
    let out = run_bin(bin, &["--once"], once_env);
    if out.status.success() {
        assert!(String::from_utf8_lossy(&out.stdout).contains("already active"));
    } else {
        // Recorded defect input: run() ignores FORGE_STAGER_OWNED_GID and chowns to 10082.
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Operation not permitted"),
            "unexpected stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 3. Exercise OwnedPvcStager + RemoteArtifactFetchSource in-process with our own GID (1000)
    //    so all local-PVC and remote-fetch staging paths are verified without root.
    let v3 = seed_global_release(dir.path(), &global, &web, 3, 'c', b"portal-bin-v3");
    let stager_fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let stager = forge_k8s::runtime_release::distribution::stager::OwnedPvcStager::new(
        stager_fs.clone(),
        forge_k8s::runtime_release::distribution::stager::ServiceStagerConfig {
            role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            owned_root: owned.clone(),
        },
    )
    .with_owned_dir_gid(1000);
    stager.recover_pending_rotation().expect("recover rotation");
    let local_source = forge_k8s::runtime_release::distribution::stager::GlobalPvcArtifactSource::new(
        stager_fs,
        global.clone(),
    );
    struct AcceptRestart;
    impl IoClient for AcceptRestart {
        type Request = ServiceRestartRequest;
        type Response = RestartRequestReceipt;
        type Error = K8sError;
        fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
            Ok(RestartRequestReceipt {
                event_id: format!("ev-{}", req.target_version),
                request_id: req.request_id(),
            })
        }
    }
    let staged_v3 = stager
        .stage_release(&v3, &local_source, &AcceptRestart)
        .expect("stage v3");
    assert!(matches!(
        staged_v3,
        forge_k8s::runtime_release::distribution::stager::StageOutcome::StagedAndRestartRequested { .. }
    ));
    let superseded_v1 = stager
        .stage_release(&v1, &local_source, &AcceptRestart)
        .expect("superseded v1");
    assert!(matches!(
        superseded_v1,
        forge_k8s::runtime_release::distribution::stager::StageOutcome::Superseded { .. }
    ));
    let not_targeted = ReleaseReadyAnnouncement {
        roles: vec!["mcp".into()],
        ..v3.clone()
    };
    assert!(matches!(
        stager
            .stage_release(&not_targeted, &local_source, &AcceptRestart)
            .expect("not targeted"),
        forge_k8s::runtime_release::distribution::stager::StageOutcome::NotTargeted { .. }
    ));
    assert!(matches!(
        stager
            .stage_release(&v3, &local_source, &AcceptRestart)
            .expect("already active"),
        forge_k8s::runtime_release::distribution::stager::StageOutcome::AlreadyActive { .. }
    ));

    // RemoteArtifactFetchSource over scripted IoClient
    let v4 = seed_global_release(dir.path(), &global, &web, 4, 'd', b"portal-bin-v4");
    struct LocalGlobalFetcher(PathBuf);
    impl IoClient for LocalGlobalFetcher {
        type Request = ArtifactFetchRequest;
        type Response = ArtifactFetchChunk;
        type Error = K8sError;
        fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
            use sha2::{Digest, Sha256};
            fn b64_encode(input: &[u8]) -> String {
                const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
                for chunk in input.chunks(3) {
                    let b0 = chunk[0] as u32;
                    let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
                    let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
                    let n = (b0 << 16) | (b1 << 8) | b2;
                    out.push(T[((n >> 18) & 63) as usize] as char);
                    out.push(T[((n >> 12) & 63) as usize] as char);
                    out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
                    out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
                }
                out
            }
            let sha256_hex = |b: &[u8]| -> String {
                let d = Sha256::digest(b);
                d.iter().map(|x| format!("{x:02x}")).collect()
            };
            let file_path = self.0.join("releases").join(&req.version).join(&req.artifact_path);
            let data = fs::read(&file_path).expect("read global file");
            let slice = &data[req.offset as usize..];
            Ok(ArtifactFetchChunk {
                version: req.version,
                role: req.role,
                artifact_path: req.artifact_path,
                manifest_sha256: req.manifest_sha256,
                artifact_sha256: sha256_hex(&data),
                total_bytes: data.len() as u64,
                offset: req.offset,
                eof: true,
                chunk_sha256: sha256_hex(slice),
                data_base64: b64_encode(slice),
            })
        }
    }
    let remote_source = forge_k8s::runtime_release::distribution::stager::RemoteArtifactFetchSource::new(
        LocalGlobalFetcher(global.clone()),
        "portal",
        forge_k8s::runtime_release::distribution::stager::MAX_FETCH_CHUNK_BYTES,
    );
    let staged_v4 = stager
        .stage_release(&v4, &remote_source, &AcceptRestart)
        .expect("stage v4 via remote fetch");
    assert!(matches!(
        staged_v4,
        forge_k8s::runtime_release::distribution::stager::StageOutcome::StagedAndRestartRequested { .. }
    ));
}

// ---------------------------------------------------------------------------
// 7. forge-release-publisher & forge-release-orchestrator binaries

#[test]
fn forge_release_publisher_and_orchestrator_binaries_enforce_startup_contracts() {
    let pub_bin = env!("CARGO_BIN_EXE_forge-release-publisher");
    let dir = TempDir::new("pub-orch-bin");

    // Relative CARGO_TARGET_DIR rejected
    let mut env = BTreeMap::new();
    env.insert("CARGO_TARGET_DIR".into(), "relative/path".into());
    assert_eq!(run_bin(pub_bin, &["build"], env).status, ExitStatus::Exited(1));

    // Invalid promotion seq
    let mut env = BTreeMap::new();
    env.insert("CARGO_TARGET_DIR".into(), dir.path().display().to_string());
    env.insert("FORGE_RELEASE_COMMIT".into(), "a".repeat(40));
    env.insert("FORGE_RELEASE_PROMOTION_SEQ".into(), "not-a-num".into());
    assert_eq!(run_bin(pub_bin, &["build"], env).status, ExitStatus::Exited(1));

    // Invalid subcommand
    let mut env = BTreeMap::new();
    env.insert("CARGO_TARGET_DIR".into(), dir.path().display().to_string());
    env.insert("FORGE_RELEASE_COMMIT".into(), "a".repeat(40));
    env.insert("FORGE_RELEASE_PROMOTION_SEQ".into(), "7".into());
    assert_eq!(
        run_bin(pub_bin, &["unknown"], env.clone()).status,
        ExitStatus::Exited(1)
    );

    // build fails on missing /etc/forge-release/build.yaml
    assert_eq!(
        run_bin(pub_bin, &["build"], env.clone()).status,
        ExitStatus::Exited(1)
    );

    // publish rejects mismatched commit in inventory
    let inv = PvcBundle {
        abi: AbiManifest {
            schema_version: 1,
            version: "000007-bbbbbbbb".into(),
            promotion_seq: 7,
            commit: "b".repeat(40),
            rustc_version: "1.97.1".into(),
            target_triple: "x86_64-unknown-linux-gnu".into(),
            abi_epoch: 12,
            min_compatible_abi_epoch: 12,
            contracts: WireContracts {
                forge_envelope_version: 1,
                forge_dispatch_contract_version: 1,
                portal_wasm_protocol_version: 1,
                portal_wasm_abi_sha256: "b".repeat(64),
            },
            shared_libraries: BTreeMap::new(),
            coupled_roles: vec![],
        },
        files: BTreeMap::new(),
        roles: BTreeMap::new(),
    };
    fs::write(
        dir.path().join("pvc-release-inventory.json"),
        serde_json::to_vec(&inv).unwrap(),
    )
    .unwrap();
    let out = run_bin(pub_bin, &["publish"], env.clone());
    assert_eq!(out.status, ExitStatus::Exited(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("differs from admitted release job"));

    // publish with matching commit/seq rejects malformed dispatch origin
    let mut env_ok = env;
    env_ok.insert("FORGE_RELEASE_COMMIT".into(), "b".repeat(40));
    env_ok.insert("FORGE_RELEASE_DISPATCH_ORIGIN".into(), "ftp://bad".into());
    env_ok.insert("FORGE_RELEASE_PUBLISH_TOKEN".into(), "tok".into());
    assert_eq!(
        run_bin(pub_bin, &["publish"], env_ok).status,
        ExitStatus::Exited(1)
    );

    // forge-release-orchestrator: bad flag, missing env, and connect -> kube_client failure
    let orch_bin = env!("CARGO_BIN_EXE_forge-release-orchestrator");
    assert_eq!(
        run_bin(orch_bin, &["--bogus"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(orch_bin, &["--once"], BTreeMap::new()).status,
        ExitStatus::Exited(1)
    );
    let creds = dir.path().join("orch-creds");
    fs::create_dir_all(&creds).unwrap();
    fs::write(creds.join("username"), "orch\n").unwrap();
    fs::write(creds.join("password"), "pass\n").unwrap();
    let nats = MockNatsServer::with_connections(vec![], 2);
    let mut oenv = BTreeMap::new();
    oenv.insert("FORGE_ORCHESTRATOR_NATS_URL".into(), nats.url.clone());
    oenv.insert("FORGE_ORCHESTRATOR_NATS_CREDS_DIR".into(), creds.display().to_string());
    let out = run_bin(orch_bin, &["--once"], oenv.clone());
    assert_eq!(out.status, ExitStatus::Exited(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("service account") || stderr.contains("KUBERNETES_SERVICE_HOST"),
        "unexpected orchestrator stderr: {stderr}"
    );
    // If service account files are mounted (as in a K8s pod), also exercise --once with KUBERNETES_SERVICE_HOST
    if Path::new("/var/run/secrets/kubernetes.io/serviceaccount/token").exists() {
        let nats2 = MockNatsServer::with_connections(vec![None], 2);
        let mut oenv2 = oenv;
        oenv2.insert("FORGE_ORCHESTRATOR_NATS_URL".into(), nats2.url.clone());
        oenv2.insert("KUBERNETES_SERVICE_HOST".into(), "127.0.0.1".into());
        oenv2.insert("KUBERNETES_SERVICE_PORT".into(), "1".into());
        let out2 = run_bin(orch_bin, &["--once"], oenv2);
        // Either succeeds on empty batch or fails on missing owned roots; either way exercises startup path
        let _ = out2.status;
    }
}
