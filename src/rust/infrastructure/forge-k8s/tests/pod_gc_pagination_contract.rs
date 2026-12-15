//! Loopback TLS HTTPS contract tests for `forge-pod-gc` pagination (`limit` + `continue`),
//! server-side `fieldSelector=status.phase!=Running,status.phase!=Pending`, `410 Gone` retry,
//! duplicate continue-token protection, and CLI `--list-page-limit` handling.

use forge_clients::fs::{FsOps, FsService, MemoryFsClient};
use forge_clients::process::{
    EnvPolicy, ExitStatus, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::pod_gc::{PodGcConfig, PodGcKubeRequest, PodGcKubeResponse, TlsPodGcKubeClient};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-pod-gc-page-{tag}-{}-{id}",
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

fn run_bin(bin: &str, args: &[&str]) -> ProcessResponse {
    let mut argv = vec![bin.to_string()];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let response = SystemProcessClient::default()
        .execute(ProcessRequest {
            argv,
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: vec!["LLVM_PROFILE_FILE".into(), "PATH".into(), "TMPDIR".into()],
                set: BTreeMap::new(),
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

const PYTHON_HTTPS_SERVER: &str = r#"
import http.server, json, ssl, sys, threading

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

        let openssl_ca = run_bin(
            "openssl",
            &[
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
                "/CN=pod-gc-page-ca",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
            ],
        );
        assert!(
            openssl_ca.status.success(),
            "openssl ca failed: {}",
            String::from_utf8_lossy(&openssl_ca.stderr)
        );
        let openssl_csr = run_bin(
            "openssl",
            &[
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
            ],
        );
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
        let openssl_leaf = run_bin(
            "openssl",
            &[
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
            ],
        );
        assert!(
            openssl_leaf.status.success(),
            "openssl leaf failed: {}",
            String::from_utf8_lossy(&openssl_leaf.stderr)
        );

        fs::write(&queue_path, serde_json::to_string(&responses).unwrap()).unwrap();
        fs::write(&script_path, PYTHON_HTTPS_SERVER).unwrap();

        let child = Command::new("python3")
            .args([
                script_path.to_str().unwrap(),
                leaf_cert_path.to_str().unwrap(),
                leaf_key_path.to_str().unwrap(),
                queue_path.to_str().unwrap(),
                log_path.to_str().unwrap(),
                port_path.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn loopback https server");

        let mut port = None;
        for _ in 0..100 {
            if let Ok(raw) = fs::read_to_string(&port_path) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    port = Some(trimmed.to_string());
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        let port = port.expect("loopback https server did not write port");
        let ca_pem = fs::read(&cert_path).expect("read ca pem");

        Self {
            _dir: dir,
            child,
            url: format!("https://127.0.0.1:{port}"),
            ca_cert_path: cert_path,
            ca_pem,
            log_path,
        }
    }

    fn recorded_paths(&self) -> Vec<String> {
        let raw = fs::read_to_string(&self.log_path).expect("read request log");
        raw.lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["path"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }
}

impl Drop for LoopbackHttpsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pod_json(namespace: &str, name: &str, phase: &str) -> Value {
    json!({
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("uid-{name}"),
            "creationTimestamp": "2020-01-01T00:00:00Z"
        },
        "status": {
            "phase": phase,
            "containerStatuses": [{
                "state": {"terminated": {"finishedAt": "2020-01-01T00:05:00Z"}}
            }]
        }
    })
}

#[test]
fn tls_pod_gc_kube_client_paginates_with_field_selector_retries_410_and_rejects_loops() {
    let tok_page_2 = "eyJ2IjoibWV0YS5rOHMuaW8vdjEiLCJydiI6MSwic3RhcnQiOiJwMSsvPSJ9=";
    let tok_page_3 = "eyJ2IjoibWV0YS5rOHMuaW8vdjEiLCJydiI6Miwic3RhcnQiOiJwMisvPSJ9=";

    let responses = vec![
        // Scenario A: 3-page pagination with encoded continue tokens + cross-page dedup
        json!({"status": 200, "body": {
            "metadata": {"continue": tok_page_2},
            "items": [
                pod_json("mission-control", "pod-1", "Failed"),
                pod_json("mission-control", "pod-2", "Succeeded")
            ]
        }}),
        json!({"status": 200, "body": {
            "metadata": {"continue": tok_page_3},
            "items": [
                pod_json("mission-control", "pod-2", "Succeeded"),
                pod_json("mission-control", "pod-3", "Failed")
            ]
        }}),
        json!({"status": 200, "body": {
            "metadata": {"continue": ""},
            "items": [pod_json("mission-control", "pod-4", "Succeeded")]
        }}),
        // Scenario B: HTTP 410 Gone mid-pagination restarts cleanly once from page 1
        json!({"status": 200, "body": {
            "metadata": {"continue": "expired+tok/1="},
            "items": [pod_json("mission-control", "stale-pre-410", "Failed")]
        }}),
        json!({"status": 410, "body": {"reason": "Expired"}}),
        json!({"status": 200, "body": {
            "metadata": {"continue": ""},
            "items": [pod_json("mission-control", "fresh-post-410", "Failed")]
        }}),
        // Scenario C: duplicate continue token fails closed with Parse error
        json!({"status": 200, "body": {
            "metadata": {"continue": "loop-tok"},
            "items": [pod_json("mission-control", "pod-loop-1", "Failed")]
        }}),
        json!({"status": 200, "body": {
            "metadata": {"continue": "loop-tok"},
            "items": [pod_json("mission-control", "pod-loop-2", "Failed")]
        }}),
    ];

    let server = LoopbackHttpsServer::start("client", responses);
    let cfg = PodGcConfig {
        api_server_url: server.url.clone(),
        ca_cert_path: PathBuf::from("/ca.crt"),
        bearer_token_path: PathBuf::from("/token"),
        namespaces: vec!["mission-control".into()],
        list_page_limit: 2,
        ..PodGcConfig::default()
    };
    let mem = MemoryFsClient::new();
    mem.seed_file(PathBuf::from("/ca.crt"), server.ca_pem.clone());
    mem.seed_file(PathBuf::from("/token"), b"gc-tok-page\n".to_vec());
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
    let client = TlsPodGcKubeClient::from_config(cfg, fs).expect("build paginated gc client");

    let PodGcKubeResponse::NamespacePods(pods) = client
        .execute(PodGcKubeRequest::ListNamespacePods {
            namespace: "mission-control".into(),
        })
        .expect("3-page list")
    else {
        panic!("expected NamespacePods");
    };
    let names: Vec<&str> = pods.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["pod-1", "pod-2", "pod-3", "pod-4"]);

    let PodGcKubeResponse::NamespacePods(restarted) = client
        .execute(PodGcKubeRequest::ListNamespacePods {
            namespace: "mission-control".into(),
        })
        .expect("410 restart should succeed")
    else {
        panic!("expected NamespacePods");
    };
    assert_eq!(restarted.len(), 1);
    assert_eq!(restarted[0].name, "fresh-post-410");

    assert!(matches!(
        client
            .execute(PodGcKubeRequest::ListNamespacePods {
                namespace: "mission-control".into(),
            })
            .unwrap_err(),
        K8sError::Parse(msg) if msg.contains("duplicate pagination continue token")
    ));

    let paths = server.recorded_paths();
    let base = "/api/v1/namespaces/mission-control/pods?fieldSelector=status.phase%21%3DRunning%2Cstatus.phase%21%3DPending&limit=2";
    assert_eq!(paths[0], base);
    assert_eq!(
        paths[1],
        format!("{base}&continue=eyJ2IjoibWV0YS5rOHMuaW8vdjEiLCJydiI6MSwic3RhcnQiOiJwMSsvPSJ9%3D")
    );
    assert_eq!(
        paths[2],
        format!("{base}&continue=eyJ2IjoibWV0YS5rOHMuaW8vdjEiLCJydiI6Miwic3RhcnQiOiJwMisvPSJ9%3D")
    );
    assert_eq!(paths[3], base);
    assert_eq!(paths[4], format!("{base}&continue=expired%2Btok%2F1%3D"));
    assert_eq!(paths[5], base);
}

#[test]
fn forge_pod_gc_binary_paginates_and_validates_list_page_limit() {
    let bin = env!("CARGO_BIN_EXE_forge-pod-gc");
    let dir = TempDir::new("cli");

    assert_eq!(
        run_bin(bin, &["reap", "--list-page-limit", "0"]).status,
        ExitStatus::Exited(1)
    );
    assert_eq!(
        run_bin(bin, &["reap", "--list-page-limit", "nope"]).status,
        ExitStatus::Exited(1)
    );

    let responses = vec![
        // Page 1
        json!({"status": 200, "body": {
            "metadata": {"continue": "page+2/tok="},
            "items": [pod_json("mission-control", "stage2-old-1", "Failed")]
        }}),
        // Page 2
        json!({"status": 200, "body": {
            "metadata": {"continue": ""},
            "items": [pod_json("mission-control", "stage2-old-2", "Succeeded")]
        }}),
        // Delete stage2-old-1 (GET + DELETE)
        json!({"status": 200, "body": {"metadata": {"uid": "uid-stage2-old-1"}, "status": {"phase": "Failed"}}}),
        json!({"status": 200, "body": {}}),
        // Delete stage2-old-2 (GET + DELETE)
        json!({"status": 200, "body": {"metadata": {"uid": "uid-stage2-old-2"}, "status": {"phase": "Succeeded"}}}),
        json!({"status": 200, "body": {}}),
    ];
    let server = LoopbackHttpsServer::start("cli-bin", responses);
    let token_path = dir.path().join("token");
    fs::write(&token_path, "pod-gc-cli-token\n").unwrap();

    let out = run_bin(
        bin,
        &[
            "reap",
            "--api-server-url",
            &server.url,
            "--ca-cert",
            server.ca_cert_path.to_str().unwrap(),
            "--bearer-token",
            token_path.to_str().unwrap(),
            "--namespaces",
            "mission-control",
            "--list-page-limit",
            "1",
            "--enforce",
        ],
    );
    assert!(
        out.status.success(),
        "forge-pod-gc stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("parse report json");
    assert_eq!(report["scanned_pods"], 2);
    assert_eq!(report["candidates"].as_array().unwrap().len(), 2);
    assert!(report["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["deleted"] == true));

    let paths = server.recorded_paths();
    assert_eq!(
        paths[0],
        "/api/v1/namespaces/mission-control/pods?fieldSelector=status.phase%21%3DRunning%2Cstatus.phase%21%3DPending&limit=1"
    );
    assert_eq!(
        paths[1],
        "/api/v1/namespaces/mission-control/pods?fieldSelector=status.phase%21%3DRunning%2Cstatus.phase%21%3DPending&limit=1&continue=page%2B2%2Ftok%3D"
    );
}
