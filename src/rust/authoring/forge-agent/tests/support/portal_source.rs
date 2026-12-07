//! Pair a browser with a real portal and read a disposable project over the agent's mTLS listener.
use super::open_observer::{opens, watch};
use super::support::{Fixture, Server};
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_ide_web_host::{load_config, register_host, Host, ServeOutcome};
use forge_scene::bdd::{ensure, verify, Steps};
use nix::sys::inotify::Inotify;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

const SOURCE: &str = "hello";
const SHA: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

/// Send the same correlated envelope as the browser to the listening host.
fn browser(host: &Host, destination: &str, body: Value, fields: &str) -> (String, Value) {
    let origin = host.origin();
    let authority = origin.split_once("://").unwrap().1;
    let body = body.to_string();
    let raw = format!("POST /forge/v1/dispatch HTTP/1.1\r\nHost: {authority}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Request-Id: browser-1\r\nForge-Destination: {destination}\r\n{fields}\r\n{body}",body.len());
    let address = host.local_addr().unwrap();
    let client = thread::spawn(move || {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    });
    let until = Instant::now() + Duration::from_secs(8);
    while host.serve_next(&AtomicBool::new(false)).unwrap() != ServeOutcome::Served {
        assert!(
            Instant::now() < until,
            "portal did not accept the browser request"
        );
        thread::yield_now();
    }
    let raw = client.join().unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "{}",
        head.lines().next().unwrap()
    );
    (head.to_owned(), serde_json::from_str(body).unwrap())
}

struct Portal {
    host: Host,
    _agent: Server,
    _files: Fixture,
    auth: String,
    epoch: String,
    allowed: Inotify,
    private: Inotify,
}
impl Portal {
    fn start() -> Self {
        let files = Fixture::new();
        let selected = files.project.join("note.txt");
        fs::write(&selected, SOURCE).unwrap();
        let private = files.root.join("private");
        fs::create_dir(&private).unwrap();
        let hidden = private.join("internal.txt");
        fs::write(&hidden, "unpublished source").unwrap();
        let mut config = files.server_config();
        config["projects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"alias":"private","root":private}));
        let agent = files.start(&config, None);
        let assets = files.root.join("assets");
        fs::create_dir(&assets).unwrap();
        let entries: Vec<_> = [
            "index.html",
            "style.css",
            "main.js",
            "worker.js",
            "app.wasm",
        ]
        .into_iter()
        .map(|p| {
            fs::write(assets.join(p), SOURCE).unwrap();
            json!({"path":p,"sha256":SHA})
        })
        .collect();
        fs::write(
            assets.join("manifest.json"),
            json!({"format_version":1,"abi_version":19,"files":entries}).to_string(),
        )
        .unwrap();
        let config = files.config("portal.json",&json!({"bind":"127.0.0.1:0","assets":assets,
            "credentials":files.credentials("client"),"nodes":[{"key":"lab","label":"Local","projects":["workspace","private"],"address":agent.address,"server_name":"localhost","node":"test-node","incarnation":"test-host"}]}));
        let ((), factory) = Registry::new()
            .register(register_host("portal", load_config(&config).unwrap()).unwrap())
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories();
        let host = factory.create().unwrap();
        let (head, paired) = browser(
            &host,
            "ui.session.open",
            json!({"kind":"pair","request_id":"browser-1","code":host.pairing_code().unwrap()}),
            "",
        );
        let cookie = head
            .lines()
            .find_map(|h| h.strip_prefix("Set-Cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let auth = format!(
            "Cookie: {cookie}\r\nForge-CSRF: {}\r\n",
            paired["csrf"].as_str().unwrap()
        );
        Self {
            allowed: watch(&selected),
            private: watch(&hidden),
            host,
            _agent: agent,
            _files: files,
            auth,
            epoch: paired["event"]["catalog"]["session_epoch"]
                .as_str()
                .unwrap()
                .to_owned(),
        }
    }
    fn request(&self, project: &str, entry: Option<&Value>) -> Value {
        let expires = forge_remote::now_unix_ms().unwrap() + 5000;
        let fields = format!("{}Forge-Target-Node: test-node\r\nForge-Target-Incarnation: test-host\r\nForge-Expires-Unix-Ms: {expires}\r\n",self.auth);
        let kind = if entry.is_some() { "source" } else { "inspect" };
        let dest = format!("ide.{kind}");
        let token = json!({"session_epoch":self.epoch,"revision":1,"request_id":"browser-1"});
        let mut r = json!({"token":token,"node_key":"lab","target_node":"test-node","target_incarnation":"test-host","project":project,"destination":dest,"contract_version":1,"expires_unix_ms":expires});
        if let Some(entry) = entry {
            r["token"]["revision"] = 2.into();
            r["report"] = token;
            r["entry"] = entry.clone();
        }
        browser(&self.host, &dest, json!({"kind":kind,"request":r}), &fields).1["event"]["result"]
            .clone()
    }
}

#[derive(Default)]
struct World {
    portal: Option<Portal>,
    outcome: Value,
}
fn start(w: &mut World, _: &[String]) -> Result<(), String> {
    w.portal = Some(Portal::start());
    Ok(())
}
fn open_file(w: &mut World, _: &[String]) -> Result<(), String> {
    let p = w.portal.as_ref().unwrap();
    let inspect = p.request("workspace", None);
    let report = &inspect["outcome"]["report"];
    ensure(
        report["complete"] == true && opens(&p.allowed) > 0,
        "agent did not inspect the granted snapshot",
    )?;
    let file = report["entries"]
        .as_array()
        .ok_or("missing entries")?
        .iter()
        .find(|e| e["name"]["value"] == "note.txt")
        .ok_or("selected entry absent")?;
    w.outcome = p.request("workspace", Some(&file["id"]));
    Ok(())
}
fn shows_file(w: &mut World, _: &[String]) -> Result<(), String> {
    let p = w.portal.as_ref().unwrap();
    ensure(
        w.outcome["project"] == "workspace"
            && w.outcome["token"]["revision"] == 2
            && w.outcome["report"]["session_epoch"] == p.epoch
            && w.outcome["outcome"]["document"] == json!({"text":SOURCE,"sha256":SHA})
            && opens(&p.allowed) > 0,
        "displayed bytes, digest, token or source file open did not match",
    )
}
fn request_private(w: &mut World, _: &[String]) -> Result<(), String> {
    let p = w.portal.as_ref().unwrap();
    // A positive control establishes that both filesystem watches observe actual opens.
    fs::read(p._files.root.join("private/internal.txt")).unwrap();
    ensure(opens(&p.private) > 0, "missing control observation")?;
    w.outcome = p.request("private", None);
    Ok(())
}
fn denied(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.outcome["project"] == "private"
            && w.outcome["token"]["request_id"] == "browser-1"
            && w.outcome["outcome"]["category"] == "denied"
            && w.outcome["outcome"].get("report").is_none()
            && opens(&w.portal.as_ref().unwrap().private) == 0,
        "ungranted project was opened or denial was lost",
    )
}
#[test]
fn portal_inspects_only_granted_source_through_the_installed_agent() {
    let steps = Steps::<World>::new()
        .given(
            "the portal can authenticate to the source inspection agent with mutual TLS",
            start,
        )
        .when("a user opens a file in the granted project", open_file)
        .then(
            "the portal displays the file from the selected source snapshot",
            shows_file,
        )
        .given(
            "the agent can check the portal certificate and project grant",
            start,
        )
        .when(
            "the peer identity is invalid or the request names an ungranted project",
            request_private,
        )
        .then("inspection is denied before a file is read", denied);
    assert_eq!(
        verify(
            include_str!(
                "../../../../forge-scene/features/forge_edge_portal_source_inspection.feature"
            ),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}
