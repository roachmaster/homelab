//! External-consumer proof of opt-in work admission, without a database/agent.
use super::*;
use forge_portal_web::{WorkConfig, WorkMode};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
};

const TASK: &str = "00000000-0000-0000-0000-000000000001";
const OTHER: &str = "00000000-0000-0000-0000-000000000002";
const PROJECT: &str = "coding-only";
const STAMP: &str = "2026-11-19T17:00:00Z";

#[test]
fn negotiated_delivery_is_typed_and_invalid_source_evidence_fails_closed() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut response = opened();
    response["event"]["task"]["delivery"] = json!({
        "verification_id":OTHER,"source_kind":"native","commit_sha":"c".repeat(40),
        "tree_sha":"d".repeat(40),"updated_at":STAMP,
        "verification":{"status":"passed","updated_at":STAMP,"summary":"Exact main passed.","build_number":7},
        "repair":{"status":"none","round":0,"max_rounds":20,"task_id":null,"updated_at":STAMP,"summary":"No repair."},
        "release":{"status":"deployed","release_id":OTHER,"receipt_sha256":"e".repeat(64),"updated_at":STAMP,"summary":"Activation confirmed."}
    });
    let mut invalid = response.clone();
    invalid["event"]["task"]["delivery"]["release"]["receipt_sha256"] = json!("not-proof");
    let worker = backend(upstream, vec![(200, response.clone()), (200, invalid)]);
    assert_reply(
        &host,
        "ide.work.get",
        task_request("work_get"),
        &auth,
        200,
        response,
    );
    assert_reply(
        &host,
        "ide.work.get",
        task_request("work_get"),
        &auth,
        503,
        failure("unavailable"),
    );
    worker.join().unwrap();
}

fn settings(files: &Files, upstream: &TcpListener) -> WorkConfig {
    let token_file = files.0.join("work.token");
    fs::write(&token_file, "a".repeat(64)).unwrap();
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    WorkConfig {
        endpoint: upstream.local_addr().unwrap(),
        token_file,
        // This grant is intentionally absent from the node's inspection grants.
        allowed_projects: vec![PROJECT.into()],
        allowed_profiles: vec!["agy-plan-v1".into()],
        allowed_modes: vec![WorkMode::Plan],
        mcp_presence: None,
    }
}

fn configured(files: &Files, upstream: &TcpListener) -> Host {
    let mut value = config(files);
    value.work = Some(settings(files, upstream));
    assert!(value.chat.is_none());
    host_with_config(value).0
}

#[test]
fn organized_work_list_keeps_authenticated_scope_and_validates_current_workflow_projection() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut root = summary();
    root["status"] = json!("awaiting_review");
    root["workflow_required"] = json!(true);
    root["workflow_phase"] = json!("code_review");
    root["workflow_enabled"] = json!(true);
    root["updated_at"] = json!("2026-11-19T19:00:00Z");
    let response = reply(
        "work_listed",
        json!({"project_alias":PROJECT,"tasks":[root],"next_cursor":null,
        "scope_counts":{"active":1,"attention":2,"history":3,"all":6}}),
    );
    let worker = backend(
        upstream,
        vec![(200, response.clone()), (200, response.clone())],
    );
    let mut request = common("work_list");
    request["status_filter"] = json!("active");
    assert_reply(
        &host,
        "ide.work.list",
        request.clone(),
        &auth,
        200,
        response,
    );
    request["status_filter"] = json!("attention");
    assert_reply(
        &host,
        "ide.work.list",
        request,
        &auth,
        503,
        failure("unavailable"),
    );
    worker.join().unwrap();
}

fn common(kind: &str) -> Value {
    json!({"kind":kind,"request_id":"request-1","project_alias":PROJECT})
}

fn submit() -> Value {
    let mut value = common("work_submit");
    for (key, field) in json!({"base_revision":"a".repeat(40),"mode":"plan",
        "agent_profile":"agy-plan-v1","prompt":"Review the code 🛠","acceptance_criteria":"Document findings",
        "idempotency_key":"assignment-1"}).as_object().unwrap() {
        value[key] = field.clone();
    }
    value
}

fn task_request(kind: &str) -> Value {
    let mut value = common(kind);
    value["task_id"] = json!(TASK);
    value
}

fn summary() -> Value {
    json!({"task_id":TASK,"correlation_id":OTHER,"project_alias":PROJECT,"base_revision":"a".repeat(40),"mode":"plan",
        "agent_profile":"agy-plan-v1","recipe_digest":"b".repeat(64),"status":"queued",
        "revision":1,"created_at":STAMP})
}

fn opened() -> Value {
    let mut task = summary();
    task["prompt"] = submit()["prompt"].clone();
    task["acceptance_criteria"] = submit()["acceptance_criteria"].clone();
    reply("work_opened", json!({"task":task}))
}

fn reply(kind: &str, fields: Value) -> Value {
    let mut event = fields;
    event["kind"] = json!(kind);
    event["request_id"] = json!("request-1");
    json!({"protocol_version":1,"event":event})
}

fn receipt() -> Value {
    reply(
        "work_submitted",
        json!({"task_id":TASK,"project_alias":PROJECT,
        "revision":1,"status":"queued","recipe_digest":"b".repeat(64)}),
    )
}

fn failure(code: &str) -> Value {
    reply("work_failed", json!({"code":code}))
}

fn assert_reply(
    host: &Host,
    destination: &str,
    body: Value,
    auth: &str,
    status: u16,
    expected: Value,
) {
    let response = exchange(host, post(host, destination, body, auth));
    assert!(
        response.starts_with(&format!("HTTP/1.1 {status} ")),
        "{response}"
    );
    assert!(response.contains("Cache-Control: no-store"));
    let (_, bytes) = response.split_once("\r\n\r\n").unwrap();
    assert_eq!(serde_json::from_str::<Value>(bytes).unwrap(), expected);
}

fn authenticate(host: &Host) -> String {
    let (cookie, csrf, _) = paired(host);
    format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n")
}

fn no_calls(upstream: &TcpListener) {
    upstream.set_nonblocking(true).unwrap();
    assert_eq!(
        upstream.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    upstream.set_nonblocking(false).unwrap();
}

/// The selected injected loopback instance receives only the native credential.
fn backend(upstream: TcpListener, responses: Vec<(u16, Value)>) -> thread::JoinHandle<Vec<Value>> {
    thread::spawn(move || {
        let mut received = Vec::new();
        for (status, response) in responses {
            let (mut socket, _) = upstream.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "POST /v1/dispatch HTTP/1.1\r\n");
            let mut headers = BTreeMap::new();
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.trim_end().split_once(": ").unwrap();
                headers.insert(name.to_ascii_lowercase(), value.to_owned());
            }
            assert_eq!(
                headers["authorization"],
                format!("Bearer {}", "a".repeat(64))
            );
            assert_eq!(headers["forge-envelope-version"], "1");
            assert_eq!(headers["forge-contract-version"], "1");
            if headers["forge-destination"].starts_with("ide.work.") {
                assert_eq!(headers["forge-delivery-version"], "1");
                assert_eq!(headers["forge-retry-events-version"], "1");
                assert_eq!(headers["forge-event-attribution-version"], "1");
            } else {
                assert!(!headers.contains_key("forge-delivery-version"));
                assert!(!headers.contains_key("forge-retry-events-version"));
                assert!(!headers.contains_key("forge-event-attribution-version"));
            }
            for key in ["cookie", "origin", "forge-csrf", "forge-target-node"] {
                assert!(!headers.contains_key(key));
            }
            let mut bytes = vec![0; headers["content-length"].parse().unwrap()];
            reader.read_exact(&mut bytes).unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                headers
                    .get("forge-defect-metadata-version")
                    .map(String::as_str),
                request
                    .get("defect_metadata_version")
                    .and_then(Value::as_u64)
                    .filter(|version| *version == 1)
                    .map(|_| "1")
            );
            assert_eq!(
                headers["forge-request-id"],
                request["request_id"].as_str().unwrap()
            );
            let kind = request["kind"].as_str().unwrap();
            let expected = if kind == "work_cicd_stage_log" {
                "ide.work.cicd.stage_log".into()
            } else if matches!(
                kind,
                "work_plan_decide" | "work_review_decide" | "work_publication_retry"
            ) {
                format!("ide.{}", kind.replace('_', "."))
            } else if let Some(suffix) = kind.strip_prefix("work_") {
                format!("ide.work.{suffix}")
            } else {
                format!("ide.usage.{}", kind.strip_prefix("usage_").unwrap())
            };
            assert_eq!(headers["forge-destination"], expected);
            received.push(request);
            let bytes = response.to_string();
            write!(
                socket,
                "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\n\r\n{bytes}",
                bytes.len()
            )
            .unwrap();
        }
        received
    })
}

include!("work/operations.rs");
include!("work/usage_and_reviews.rs");
include!("work/presence_and_defects.rs");
#[path = "work/bridge_edge.rs"]
mod bridge_edge;

#[path = "work/ci_receipts.rs"]
mod ci_receipts;
