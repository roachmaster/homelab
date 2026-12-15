//! External consumer: public imports, no inclusion of private example source.
use forge_core::bootstrap::Registry;
use forge_core::ingress::{Header, Response, RouteKey};
use forge_ide::{
    model::{Entry, Name, ProjectReport, TreeNode},
    remote::{InspectReply, RemoteInspectInput},
};
use forge_portal_web::{
    register_host, Host, HostConfig, HostError, HostLimits, InspectionPort, NodeConfig,
    ServeOutcome, SessionAuth,
};
use forge_remote::{RemoteError, Target};
use forge_remote_https::{ClientConfig, Credentials, Limits};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64},
    thread,
    time::Duration,
};
static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
struct Files(PathBuf);
impl Files {
    fn directory() -> PathBuf {
        for _ in 0..100 {
            let path = std::env::temp_dir().join(format!(
                "forge-ui-host-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture directory: {error}"),
            }
        }
        panic!("fixture directory names exhausted")
    }
    fn new() -> Self {
        let p = Self::directory();
        let mut files = Vec::new();
        for name in [
            "index.html",
            "style.css",
            "main.js",
            "worker.js",
            "app.wasm",
        ] {
            let bytes = b"test-only asset";
            fs::write(p.join(name), bytes).unwrap();
            files.push(json!({"path":name,"sha256":format!("{:x}",Sha256::digest(bytes))}));
        }
        fs::write(
            p.join("manifest.json"),
            serde_json::to_vec(&json!({"format_version":1,"abi_version":19,"files":files}))
                .unwrap(),
        )
        .unwrap();
        Self(p)
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Fake(Rc<Cell<usize>>);
impl InspectionPort for Fake {
    fn inspect(&self, r: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.0.set(self.0.get() + 1);
        Ok(InspectReply {
            responder: r.target,
            response: Response {
                header: (&Header::new(RouteKey::new("ide.inspect", 1).unwrap(), r.request_id)
                    .unwrap())
                    .into(),
                payload: ProjectReport {
                    format_version: 1,
                    complete: true,
                    entries: 1,
                    files: 0,
                    bytes_read: 0,
                    tree: TreeNode {
                        name: Name::Utf8(".".into()),
                        detail: Entry::Directory { children: vec![] },
                    },
                },
            },
        })
    }
}
fn config(f: &Files) -> HostConfig {
    HostConfig {
        chat: None,
        bind: "127.0.0.1:0".parse().unwrap(),
        public_origin: None,
        access: None,
        session_auth: SessionAuth::Pairing,
        assets: f.0.clone(),
        alternate_cooked_assets: None,
        cooked_replay_archive: None,
        studio: None,
        work: None,
        usage: None,
        limits: HostLimits::default(),
        nodes: vec![NodeConfig {
            key: "lab".into(),
            label: "Lab".into(),
            write_projects: vec![],
            projects: vec!["workspace".into()],
            transport: ClientConfig::MutualTls {
                address: "127.0.0.1:1".parse().unwrap(),
                server_name: "localhost".into(),
                target: Target::new("node", "host").unwrap(),
                roots: vec![vec![1]],
                credentials: Credentials {
                    certificate_chain: vec![vec![1]],
                    private_key_pkcs8: vec![1],
                },
                limits: Limits::default(),
            },
        }],
    }
}
#[path = "consumer/concurrency.rs"]
mod concurrency;
#[path = "consumer/connector.rs"]
mod connector;
#[path = "consumer/ide_scenarios.rs"]
mod ide_scenarios;
#[cfg(unix)]
#[path = "consumer/work.rs"]
mod work;
fn host(f: &Files) -> (Host, Rc<Cell<usize>>) {
    host_with_config(config(f))
}
fn host_with_config(config: HostConfig) -> (Host, Rc<Cell<usize>>) {
    let group = register_host("ui", config).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let calls = Rc::new(Cell::new(0));
    let ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::from([(
        "lab".into(),
        Box::new(Fake(Rc::clone(&calls))) as Box<dyn InspectionPort>,
    )]);
    (factory.create_with_ports(ports).unwrap(), calls)
}
fn exchange_bytes(host: &Host, request: String) -> Vec<u8> {
    let address = host.local_addr().unwrap();
    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(address).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        out
    });
    let stop = AtomicBool::new(false);
    loop {
        if host.serve_next(&stop).unwrap() == ServeOutcome::Served {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    client.join().unwrap()
}
fn exchange(host: &Host, request: String) -> String {
    String::from_utf8(exchange_bytes(host, request)).unwrap()
}
fn post(host: &Host, destination: &str, body: Value, extra: &str) -> String {
    let body = body.to_string();
    format!("POST /forge/v1/dispatch HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Request-Id: request-1\r\nForge-Destination: {}\r\n{}\r\n{}",host.origin().split_once("://").unwrap().1,host.origin(),body.len(),destination,extra,body)
}
fn workspace_post(host: &Host, body: &Value, auth: Option<(&str, &str)>) -> String {
    let body = body.to_string();
    let authority = host.origin().split_once("://").unwrap().1;
    let auth = auth.map_or_else(String::new, |(cookie, csrf)| {
        format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n")
    });
    format!(
        "POST /forge/v1/dispatch/workspace HTTP/1.1\r\nHost: {authority}\r\nOrigin: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{auth}\r\n{body}",
        host.origin(),
        body.len(),
    )
}

fn workspace_reply(host: &Host, body: Value, auth: (&str, &str)) -> Value {
    let response = exchange(host, workspace_post(host, &body, Some(auth)));
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers
        .lines()
        .any(|line| line == "Cache-Control: no-store"));
    serde_json::from_str(body).unwrap()
}

fn workspace_snapshot(draft: &str) -> Value {
    json!({"chat":{"selected":0,"conversations":[{"messages":[],"draft":draft}]},
           "workbench":null,"workbench_open":false})
}

fn paired(host: &Host) -> (String, String, String) {
    session_values(host, &pair_response(host))
}
fn pair_response(host: &Host) -> String {
    exchange(
        host,
        post(
            host,
            "ui.session.open",
            json!({"kind":"pair","request_id":"request-1","code":host.pairing_code().unwrap()}),
            "",
        ),
    )
}
fn resumed(host: &Host, cookie: Option<&str>) -> (String, String, String) {
    let r = exchange(
        host,
        post(
            host,
            "ui.session.resume",
            json!({"kind":"resume","request_id":"request-1"}),
            &cookie.map_or_else(String::new, |value| format!("Cookie: {value}\r\n")),
        ),
    );
    session_values(host, &r)
}
fn session_values(host: &Host, r: &str) -> (String, String, String) {
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    let cookie_header = r
        .lines()
        .find_map(|s| s.strip_prefix("Set-Cookie: "))
        .unwrap();
    assert_eq!(
        cookie_header.split(';').any(|part| part.trim() == "Secure"),
        host.origin().starts_with("https://")
    );
    let cookie = cookie_header.split(';').next().unwrap().to_owned();
    let body: Value = serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap();
    (
        cookie,
        body["csrf"].as_str().unwrap().into(),
        body["event"]["catalog"]["session_epoch"]
            .as_str()
            .unwrap()
            .into(),
    )
}
fn inspect(host: &Host, cookie: &str, csrf: &str, epoch: &str, project: &str) -> String {
    let expires = forge_remote::now_unix_ms().unwrap() + 4000;
    post(host,"ide.inspect",json!({"kind":"inspect","request":{"token":{"session_epoch":epoch,"revision":1,"request_id":"request-1"},"node_key":"lab","target_node":"node","target_incarnation":"host","project":project,"destination":"ide.inspect","contract_version":1,"expires_unix_ms":expires}}),&format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\nForge-Target-Node: node\r\nForge-Target-Incarnation: host\r\nForge-Expires-Unix-Ms: {expires}\r\n"))
}

struct SourcePort {
    reads: Rc<Cell<usize>>,
    corrupt: Rc<Cell<bool>>,
}
impl InspectionPort for SourcePort {
    fn inspect(&self, r: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        let text = "exact café <script> text\n";
        Ok(InspectReply {
            responder: r.target,
            response: Response {
                header: (&Header::new(RouteKey::new("ide.inspect", 1).unwrap(), r.request_id)
                    .unwrap())
                    .into(),
                payload: ProjectReport {
                    format_version: 1,
                    complete: true,
                    entries: 2,
                    files: 1,
                    bytes_read: text.len(),
                    tree: TreeNode {
                        name: Name::Utf8(".".into()),
                        detail: Entry::Directory {
                            children: vec![TreeNode {
                                name: Name::Utf8("notes.txt".into()),
                                detail: Entry::File {
                                    size_bytes: text.len() as u64,
                                    content: forge_ide::model::FileContent::Text {
                                        sha256: forge_ide::source::digest(text.as_bytes()),
                                        lines: 1,
                                        rust: None,
                                    },
                                },
                            }],
                        },
                    },
                },
            },
        })
    }
    fn source(
        &self,
        r: forge_ide::remote_source::RemoteSourceInput,
    ) -> Result<forge_ide::remote_source::SourceReply, RemoteError> {
        self.reads.set(self.reads.get() + 1);
        assert_eq!(r.selection.path, vec![Name::Utf8("notes.txt".into())]);
        Ok(forge_ide::remote_source::SourceReply {
            responder: r.target,
            response: Response {
                header: (&Header::new(RouteKey::new("ide.source", 1).unwrap(), r.request_id)
                    .unwrap())
                    .into(),
                payload: forge_ide::source::SourceDocument {
                    text: if self.corrupt.get() {
                        "changed".into()
                    } else {
                        "exact café <script> text\n".into()
                    },
                    sha256: r.selection.sha256,
                },
            },
        })
    }
}
include!("consumer/origin_and_sessions.rs");
include!("consumer/static_and_routes.rs");
include!("consumer/admission_and_legacy.rs");
include!("consumer/workbench_and_relays.rs");
include!("consumer/design_and_configuration.rs");
