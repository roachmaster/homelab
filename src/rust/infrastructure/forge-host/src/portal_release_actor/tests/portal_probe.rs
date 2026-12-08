//! Real loopback protocol checks; no production service, credentials or selector.
use forge_host::portal_release_actor::{
    config::{sha, CORE},
    system::{PortalProbe, Probe},
};
use serde_json::{json, Map, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Copy)]
enum Fault {
    None,
    NestedCsrf,
    InsecureCookie,
    WrongCorrelation,
    MissingProject,
    AcceptedDenial(usize),
}
struct Request {
    headers: Vec<(String, String)>,
}
impl Request {
    fn value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn count(&self, name: &str) -> usize {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .count()
    }
}
fn run(fault: Fault) -> (Result<Map<String, Value>, String>, Vec<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server_stop = stop.clone();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        while !server_stop.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let split = loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                assert!(raw.len() < 32768);
                if let Some(n) = raw.windows(4).position(|x| x == b"\r\n\r\n") {
                    break n;
                }
            };
            let head = String::from_utf8(raw[..split].to_vec()).unwrap();
            let mut lines = head.lines();
            let start = lines.next().unwrap();
            let headers = lines
                .map(|line| {
                    let (k, v) = line.split_once(':').unwrap();
                    (k.to_owned(), v.trim().to_owned())
                })
                .collect();
            let request = Request { headers };
            let len = request
                .value("Content-Length")
                .unwrap_or("0")
                .parse::<usize>()
                .unwrap();
            while raw.len() < split + 4 + len {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buf[..n]);
                assert!(raw.len() < 32768)
            }
            let path = start.split_whitespace().nth(1).unwrap();
            let mut cookie = None;
            let (status, body) = if start.starts_with("GET ") {
                assert!(CORE.iter().any(|name| path == format!("/{name}")));
                (200, format!("asset:{path}").into_bytes())
            } else {
                let body: Value = serde_json::from_slice(&raw[split + 4..split + 4 + len]).unwrap();
                let id = if matches!(fault, Fault::WrongCorrelation) {
                    "wrong"
                } else {
                    body["request_id"].as_str().unwrap()
                };
                if body["kind"] == "resume" {
                    let attrs = if matches!(fault, Fault::InsecureCookie) {
                        "HttpOnly; SameSite=Strict; Path=/forge/v1/dispatch"
                    } else {
                        "HttpOnly; Secure; SameSite=Strict; Path=/forge/v1/dispatch"
                    };
                    cookie = Some(format!("forge_ui=test-session; {attrs}"));
                    let response = if matches!(fault, Fault::NestedCsrf) {
                        json!({"protocol_version":1,"event":{"kind":"paired","request_id":id,"csrf":"test-csrf","catalog":[]}})
                    } else {
                        json!({"protocol_version":1,"csrf":"test-csrf","event":{"kind":"paired","request_id":id,"catalog":[]}})
                    };
                    (200, serde_json::to_vec(&response).unwrap())
                } else {
                    assert_eq!(body["kind"], "work_catalog");
                    let denial = if request.value("Origin") != Some("https://portal.thedevex.com") {
                        Some((0, 400))
                    } else if request.value("Host") != Some("portal.thedevex.com") {
                        Some((1, 400))
                    } else if request.value("Cookie") != Some("forge_ui=test-session") {
                        Some((2, 401))
                    } else if request.value("Forge-CSRF") != Some("test-csrf") {
                        Some((3, 401))
                    } else {
                        None
                    };
                    let status = match (denial, fault) {
                        (Some((index, _)), Fault::AcceptedDenial(accepted))
                            if index == accepted =>
                        {
                            200
                        }
                        (Some((_, status)), _) => status,
                        _ => 200,
                    };
                    let projects = if matches!(fault, Fault::MissingProject) {
                        json!([])
                    } else {
                        json!([{"alias":"homelab"}])
                    };
                    let response = if status == 200 {
                        json!({"protocol_version":1,"event":{"kind":"work_catalog","request_id":id,"projects":projects}})
                    } else {
                        json!({})
                    };
                    (status, serde_json::to_vec(&response).unwrap())
                }
            };
            let mut response = format!(
                "HTTP/1.1 {status} fixture\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            if let Some(cookie) = cookie {
                response.push_str(&format!("Set-Cookie: {cookie}\r\n"))
            }
            response.push_str("\r\n");
            stream.write_all(response.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            requests.push(request);
        }
        requests
    });
    let inventory: Map<String, Value> = CORE
        .iter()
        .map(|name| {
            (
                format!("assets/{name}"),
                json!({"sha256":sha(format!("asset:/{name}").as_bytes())}),
            )
        })
        .collect();
    let result = PortalProbe::new("https://portal.thedevex.com", u32::from(port))
        .check(&Value::Object(inventory), "homelab");
    stop.store(true, Ordering::SeqCst);
    let requests = server.join().unwrap();
    (result, requests)
}
#[test]
fn real_probe_uses_root_csrf_and_sends_single_replaced_denial_headers() {
    let (result, requests) = run(Fault::None);
    assert_eq!(
        result.unwrap(),
        json!({"assets":5,"resume":true,"work_catalog":true,"negative_admission":4})
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(requests.len(), 11);
    for request in &requests {
        assert_eq!(request.count("Host"), 1);
        assert_eq!(request.count("Origin"), 1)
    }
    assert_eq!(requests[6].value("Forge-CSRF"), Some("test-csrf"));
    assert_eq!(requests[7].value("Origin"), Some("https://invalid.example"));
    assert_eq!(requests[8].value("Host"), Some("invalid.example"));
    assert_eq!(requests[9].value("Cookie"), None);
    assert_eq!(requests[10].value("Forge-CSRF"), Some("invalid"));
}
#[test]
fn probe_keeps_csrf_cookie_correlation_project_and_all_denial_fences() {
    for (fault, expected) in [
        (Fault::NestedCsrf, "Portal admission failed"),
        (Fault::InsecureCookie, "Portal cookie boundary changed"),
        (Fault::WrongCorrelation, "Uncorrelated portal response"),
        (Fault::MissingProject, "Portal project scope changed"),
    ] {
        assert_eq!(run(fault).0.unwrap_err(), expected)
    }
    for denial in 0..4 {
        assert_eq!(
            run(Fault::AcceptedDenial(denial)).0.unwrap_err(),
            "Portal negative admission probe failed"
        )
    }
}
