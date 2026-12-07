//! Tests the runner's authenticated dispatch and listener lifecycle.

use super::super::*;

fn headers(pairs: &[(&str, &str)]) -> Headers {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn request_id_rules() {
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "req-1")])),
        Some("req-1".to_string())
    );
    assert_eq!(request_id(&headers(&[])), None);
    assert_eq!(
        request_id(&headers(&[
            ("Forge-Request-Id", "a"),
            ("Forge-Request-Id", "b"),
        ])),
        None
    );
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "has space")])),
        None
    );
    assert_eq!(
        request_id(&headers(&[("Forge-Request-Id", "comma,sep")])),
        None
    );
}

#[test]
fn destination_rules() {
    let good = headers(&[
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.get"),
    ]);
    assert_eq!(dispatch_destination(&good).unwrap(), "ide.work.get");
    let mut extra = good.clone();
    extra.push(("Forge-Other".to_string(), "1".to_string()));
    assert!(dispatch_destination(&extra).is_err());
    let mut bad_version = good.clone();
    bad_version[0].1 = "2".to_string();
    assert!(dispatch_destination(&bad_version).is_err());
}

#[test]
fn body_rules() {
    assert!(parse_body(br#"{"a":1}"#, 1024).is_ok());
    assert!(parse_body(br#"{"a":1,"a":2}"#, 1024).is_err());
    assert!(parse_body(br#"{"a":"x"}"#, 4).is_err());
    assert!(parse_body(b"", 1024).is_err());
}

#[test]
fn listener_rules() {
    let mut env = std::collections::HashMap::new();
    assert_eq!(configured_listener(&env).unwrap(), (18083, false));
    env.insert("FORGE_RUNNER_PORT".to_string(), "abc".to_string());
    assert!(configured_listener(&env).is_err());
    env.insert("FORGE_RUNNER_PORT".to_string(), "8080".to_string());
    env.insert("FORGE_RUNNER_API_ONLY".to_string(), "1".to_string());
    assert_eq!(configured_listener(&env).unwrap(), (8080, true));
}

#[test]
fn history_failure_shape() {
    let (status, body) = history_failed(Some("r1"), 404, "not_found");
    assert_eq!(status, 404);
    assert_eq!(body["event"]["kind"], "chat_history_failed");
    assert_eq!(body["event"]["code"], "not_found");
    let (status, body) = history_failed(None, 400, "invalid_request");
    assert_eq!(status, 400);
    assert_eq!(body, json!({"error": "invalid_request"}));
}

#[test]
fn task_submission_credential_only_admits_the_plan_submission_destination() {
    let submit = headers(&[
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.submit"),
    ]);
    assert!(task_submit_route("POST", DISPATCH_PATH, &submit));
    assert!(!task_submit_route("GET", DISPATCH_PATH, &submit));
    assert!(!task_submit_route("POST", "/v1/workspace", &submit));
    for destination in ["ide.work.cancel", "ci.jenkins.event.emit"] {
        let mut wrong = submit.clone();
        wrong[2].1 = destination.into();
        assert!(!task_submit_route("POST", DISPATCH_PATH, &wrong));
    }
    let mut body = json!({
        "kind": "work_submit", "request_id": "test", "project_alias": "homelab",
        "mode": "plan", "agent_profile": "codex-primary", "base_revision": "a".repeat(40),
        "workflow_policy_digest": "b".repeat(64), "prompt": "Outline a plan",
        "acceptance_criteria": "Return an outline", "idempotency_key": "example"
    });
    let decode =
        |body: &Value| work_api::decode(work_api::WorkDestination::Submit, "test", body).unwrap();
    assert!(plan_submission(&decode(&body)));
    body["mode"] = json!("implement");
    assert!(!plan_submission(&decode(&body)));
    body["mode"] = json!("plan");
    body["auto_repair"] = json!(true);
    assert!(!plan_submission(&decode(&body)));
}

const FAKE_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const FAKE_SUBMIT_TOKEN: &str = "fedcba9876543210fedcba9876543210";

fn fixture_services() -> Services {
    let mut workspace = forge_postgres::PgConfig::new("fixture-owner");
    workspace.host = "/nonexistent/forge-runner-http-test-pg".to_string();
    workspace.connect_timeout = Duration::from_millis(50);
    workspace.statement_timeout = Duration::from_millis(50);
    Services {
        workspace,
        inference_model: None,
        work: None,
        jenkins: None,
        usage: None,
    }
}

fn bearer_auth(token: &str) -> String {
    format!("Bearer {token}")
}

fn dispatch_headers<'a>(
    auth: &'a str,
    destination: &'a str,
    req_id: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("Authorization", auth),
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", destination),
        ("Forge-Request-Id", req_id),
    ]
}

fn parse_http_response(raw: &[u8]) -> (u16, Value) {
    let split = find(raw, b"\r\n\r\n").expect("response must contain header/body separator");
    let head = std::str::from_utf8(&raw[..split]).expect("response headers must be utf-8");
    let body = &raw[split + 4..];

    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("response must contain status line");
    let mut parts = status_line.split(' ');
    assert_eq!(parts.next(), Some("HTTP/1.1"));
    let status: u16 = parts
        .next()
        .expect("response must contain status code")
        .parse()
        .expect("status code must be numeric");

    let (mut content_type, mut cache_control, mut content_length, mut connection) =
        (None, None, None, None);
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "content-type" => content_type = Some(value.trim()),
                "cache-control" => cache_control = Some(value.trim()),
                "content-length" => content_length = Some(value.trim()),
                "connection" => connection = Some(value.trim()),
                _ => {}
            }
        }
    }
    assert_eq!(content_type, Some("application/json"));
    assert_eq!(cache_control, Some("no-store"));
    assert_eq!(connection, Some("close"));
    assert_eq!(
        content_length.and_then(|value| value.parse::<usize>().ok()),
        Some(body.len()),
        "Content-Length must match body byte length"
    );

    let json: Value = serde_json::from_slice(body).expect("response body must be valid JSON");
    (status, json)
}

fn send_raw(
    raw_request: &[u8],
    ready: bool,
    task_submit_token: Option<&str>,
) -> Option<(u16, Value)> {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let addr = listener.local_addr().expect("listener local addr");
    let mut client = TcpStream::connect(addr).expect("connect loopback client");
    let timeout = Some(Duration::from_secs(2));
    client
        .set_read_timeout(timeout)
        .expect("client read timeout");
    client
        .set_write_timeout(timeout)
        .expect("client write timeout");
    let (server, _) = listener.accept().expect("accept loopback stream");
    server
        .set_read_timeout(timeout)
        .expect("server read timeout");
    server
        .set_write_timeout(timeout)
        .expect("server write timeout");

    let submit_token = task_submit_token.map(str::to_string);
    let handle = std::thread::spawn(move || {
        let services = fixture_services();
        let ready = AtomicBool::new(ready);
        handle_connection(
            server,
            &services,
            FAKE_TOKEN,
            submit_token.as_deref(),
            Some("restricted-control-fixture"),
            &ready,
        );
    });

    client.write_all(raw_request).expect("write request bytes");
    client.flush().expect("flush request bytes");
    let _ = client.shutdown(std::net::Shutdown::Write);

    let mut response = Vec::new();
    client.read_to_end(&mut response).expect("read response");
    handle.join().expect("handle_connection thread panicked");

    if response.is_empty() {
        return None;
    }
    Some(parse_http_response(&response))
}

fn send_request(
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    ready: bool,
    task_submit_token: Option<&str>,
) -> (u16, Value) {
    let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n").into_bytes();
    for (name, value) in headers {
        raw.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    raw.extend_from_slice(b"\r\n");
    if let Some(body) = body {
        raw.extend_from_slice(body);
    }
    send_raw(&raw, ready, task_submit_token).expect("expected HTTP response")
}

fn send_json_request(
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    ready: bool,
    task_submit_token: Option<&str>,
) -> (u16, Value) {
    let len = body.len().to_string();
    let mut all_headers = extra_headers.to_vec();
    all_headers.push(("Content-Type", "application/json"));
    all_headers.push(("Content-Length", &len));
    send_request(
        method,
        path,
        &all_headers,
        Some(body),
        ready,
        task_submit_token,
    )
}

fn work_submit_body(request_id: &str, mode: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "kind": "work_submit",
        "request_id": request_id,
        "project_alias": "homelab",
        "mode": mode,
        "agent_profile": "codex-primary",
        "base_revision": "a".repeat(40),
        "workflow_policy_digest": "b".repeat(64),
        "prompt": "Outline a plan",
        "acceptance_criteria": "Return an outline",
        "idempotency_key": format!("idem-{request_id}"),
    }))
    .expect("serialize work_submit body")
}

fn failure_envelope(kind: &str, request_id: &str, code: &str) -> Value {
    json!({
        "protocol_version": 1,
        "event": {
            "kind": kind,
            "request_id": request_id,
            "code": code,
        },
    })
}

#[test]
fn jenkins_and_usage_replies_keep_their_route_specific_envelopes() {
    let auth = bearer_auth(FAKE_TOKEN);
    for (destination, kind, valid, failure) in [
        (
            "ci.jenkins.events.list",
            "jenkins_failed",
            br#"{"project_alias":"homelab"}"#.as_slice(),
            br#"{"project_alias":1}"#.as_slice(),
        ),
        (
            "ide.usage.overview",
            "usage_failed",
            br#"{"kind":"usage_overview","request_id":"req-1","project_alias":"homelab"}"#
                .as_slice(),
            br#"{"kind":"usage_overview","request_id":"unbound","project_alias":"homelab"}"#
                .as_slice(),
        ),
    ] {
        let headers = [
            ("Authorization", auth.as_str()),
            ("Forge-Envelope-Version", "1"),
            ("Forge-Contract-Version", "1"),
            ("Forge-Destination", destination),
            ("Forge-Request-Id", "req-1"),
        ];
        for (body, status, code) in [
            (valid, 503, "unavailable"),
            (failure, 400, "invalid_request"),
            (b"invalid", 400, "invalid_request"),
        ] {
            assert_eq!(
                send_json_request("POST", DISPATCH_PATH, &headers, body, true, None),
                (status, failure_envelope(kind, "req-1", code))
            );
        }
    }
}

#[test]
fn serving_a_health_request_and_stopping_releases_the_loopback_listener() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(addr).unwrap();
    let timeout = Some(Duration::from_secs(2));
    client.set_read_timeout(timeout).unwrap();
    client.set_write_timeout(timeout).unwrap();
    write!(
        client,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {FAKE_TOKEN}\r\n\r\n"
    )
    .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_in_server = Arc::clone(&stop);
    let server = std::thread::spawn(move || {
        serve(
            listener,
            Arc::new(fixture_services()),
            Arc::new(FAKE_TOKEN.into()),
            Arc::new(AtomicBool::new(true)),
            stop_in_server,
        );
    });
    let mut response = Vec::new();
    let read = client.read_to_end(&mut response);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    read.unwrap();
    let (status, _) = parse_http_response(&response);
    assert_eq!(status, 200);
    assert!(
        TcpStream::connect(addr).is_err(),
        "stopped server left a listener"
    );
}

#[test]
fn handle_connection_valid_and_invalid_credentials() {
    let auth = bearer_auth(FAKE_TOKEN);
    let submit_auth = bearer_auth(FAKE_SUBMIT_TOKEN);
    let wrong_len = bearer_auth("short-token");
    let same_len_wrong = bearer_auth("0123456789abcdef0123456789abcde0");

    assert_eq!(
        send_request("GET", "/health", &[], None, true, None),
        (401, json!({"error": "unauthorized"}))
    );
    assert_eq!(
        send_request("GET", "/does-not-exist", &[], None, true, None),
        (401, json!({"error": "unauthorized"}))
    );
    assert_eq!(
        send_json_request("POST", DISPATCH_PATH, &[], b"{}", true, None),
        (401, json!({"error": "unauthorized"}))
    );

    for bad_auth in [
        "Basic dXNlcjpwYXNz",
        wrong_len.as_str(),
        same_len_wrong.as_str(),
        submit_auth.as_str(),
    ] {
        let hdrs = [("Authorization", bad_auth)];
        assert_eq!(
            send_request("GET", "/health", &hdrs, None, true, None),
            (401, json!({"error": "unauthorized"}))
        );
    }

    assert_eq!(
        send_request(
            "GET",
            "/health",
            &[("authorization", &auth)],
            None,
            true,
            None
        ),
        (200, json!({"worker_ready": true}))
    );

    // Non-dispatch routes accept any matching Authorization header.
    let multi = [
        ("Authorization", wrong_len.as_str()),
        ("Authorization", &auth),
    ];
    assert_eq!(
        send_request("GET", "/health", &multi, None, true, None),
        (200, json!({"worker_ready": true}))
    );
}

#[test]
fn handle_connection_duplicate_authorization_on_dispatch() {
    let auth = bearer_auth(FAKE_TOKEN);
    let submit_auth = bearer_auth(FAKE_SUBMIT_TOKEN);
    let wrong_auth = bearer_auth("deadbeefdeadbeefdeadbeefdeadbeef");
    let body = work_submit_body("req-dup-auth", "plan");

    for (first, second) in [
        (auth.as_str(), auth.as_str()),
        (auth.as_str(), wrong_auth.as_str()),
        (auth.as_str(), submit_auth.as_str()),
        (submit_auth.as_str(), submit_auth.as_str()),
    ] {
        let mut req_headers = dispatch_headers(first, "ide.work.submit", "req-dup-auth");
        req_headers.push(("Authorization", second));
        assert_eq!(
            send_json_request(
                "POST",
                DISPATCH_PATH,
                &req_headers,
                &body,
                true,
                Some(FAKE_SUBMIT_TOKEN),
            ),
            (401, json!({"error": "unauthorized"}))
        );
    }

    let dup_get = [
        ("Authorization", auth.as_str()),
        ("Authorization", auth.as_str()),
    ];
    assert_eq!(
        send_request(
            "GET",
            DISPATCH_PATH,
            &dup_get,
            None,
            true,
            Some(FAKE_SUBMIT_TOKEN)
        ),
        (401, json!({"error": "unauthorized"}))
    );
}

#[test]
fn handle_connection_health_readiness() {
    let auth = bearer_auth(FAKE_TOKEN);
    let hdrs = [("Authorization", auth.as_str())];
    assert_eq!(
        send_request("GET", "/health", &hdrs, None, true, None),
        (200, json!({"worker_ready": true}))
    );
    assert_eq!(
        send_request("GET", "/health", &hdrs, None, false, None),
        (503, json!({"worker_ready": false}))
    );
    assert_eq!(
        send_request("POST", "/health", &hdrs, None, true, None),
        (404, json!({"error": "not_found"}))
    );
}

#[test]
fn handle_connection_task_submit_only_denial_outside_its_route() {
    let submit_auth = bearer_auth(FAKE_SUBMIT_TOKEN);
    let submit_token = Some(FAKE_SUBMIT_TOKEN);

    let denied_cases = [
        (
            "GET",
            "/health",
            vec![("Authorization", submit_auth.as_str())],
        ),
        (
            "POST",
            "/v1/workspace",
            vec![("Authorization", submit_auth.as_str())],
        ),
        (
            "GET",
            "/unknown",
            vec![("Authorization", submit_auth.as_str())],
        ),
        (
            "GET",
            DISPATCH_PATH,
            dispatch_headers(&submit_auth, "ide.work.submit", "req-get-submit"),
        ),
        (
            "POST",
            DISPATCH_PATH,
            dispatch_headers(&submit_auth, "ide.work.cancel", "req-cancel"),
        ),
        (
            "POST",
            DISPATCH_PATH,
            dispatch_headers(&submit_auth, "ci.jenkins.events.list", "req-jenkins"),
        ),
        (
            "POST",
            DISPATCH_PATH,
            dispatch_headers(&submit_auth, "ide.usage.overview", "req-usage"),
        ),
        (
            "POST",
            DISPATCH_PATH,
            vec![
                ("Authorization", submit_auth.as_str()),
                ("Forge-Envelope-Version", "2"),
                ("Forge-Contract-Version", "1"),
                ("Forge-Destination", "ide.work.submit"),
                ("Forge-Request-Id", "req-bad-ver"),
            ],
        ),
    ];
    for (method, path, req_headers) in denied_cases {
        assert_eq!(
            send_json_request(method, path, &req_headers, b"{}", true, submit_token),
            (403, json!({"error": "denied"})),
            "expected 403 denied for {method} {path}"
        );
    }

    // On the task-submit route, non-plan submissions are denied with work_failed.
    let impl_body = work_submit_body("req-submit-impl", "implement");
    let impl_headers = dispatch_headers(&submit_auth, "ide.work.submit", "req-submit-impl");
    assert_eq!(
        send_json_request(
            "POST",
            DISPATCH_PATH,
            &impl_headers,
            &impl_body,
            true,
            submit_token
        ),
        (
            403,
            failure_envelope("work_failed", "req-submit-impl", "denied")
        )
    );

    // A valid plan submission passes route and policy checks and reaches the absent work service.
    let plan_body = work_submit_body("req-submit-plan", "plan");
    let plan_headers = dispatch_headers(&submit_auth, "ide.work.submit", "req-submit-plan");
    assert_eq!(
        send_json_request(
            "POST",
            DISPATCH_PATH,
            &plan_headers,
            &plan_body,
            true,
            submit_token
        ),
        (
            503,
            failure_envelope("work_failed", "req-submit-plan", "unavailable")
        )
    );
}

#[test]
fn handle_connection_malformed_and_rejected_dispatch_input() {
    let auth = bearer_auth(FAKE_TOKEN);

    // Missing or invalid Forge-Request-Id produces the bare invalid_request envelope.
    let no_id = [
        ("Authorization", auth.as_str()),
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.get"),
    ];
    assert_eq!(
        send_json_request("POST", DISPATCH_PATH, &no_id, b"{}", true, None),
        (400, json!({"error": "invalid_request"}))
    );
    let bad_id = dispatch_headers(&auth, "ide.work.get", "bad id");
    assert_eq!(
        send_json_request("POST", DISPATCH_PATH, &bad_id, b"{}", true, None),
        (400, json!({"error": "invalid_request"}))
    );

    // Transport-level body rule violations map to the selected API's invalid_request envelope.
    let transport_base = dispatch_headers(&auth, "ide.work.get", "req-transport");
    for extra in [
        vec![("Content-Type", "text/plain"), ("Content-Length", "2")],
        vec![
            ("Content-Type", "application/json"),
            ("Content-Length", "2"),
            ("Transfer-Encoding", "chunked"),
        ],
        vec![
            ("Content-Type", "application/json"),
            ("Content-Length", "02"),
        ],
        vec![
            ("Content-Type", "application/json"),
            ("Content-Length", "40"),
        ],
    ] {
        let mut req_headers = transport_base.clone();
        req_headers.extend(extra);
        assert_eq!(
            send_request("POST", DISPATCH_PATH, &req_headers, Some(b"{}"), true, None),
            (
                400,
                failure_envelope("work_failed", "req-transport", "invalid_request")
            )
        );
    }

    // Malformed JSON, duplicate keys, NUL bytes, and schema decode failures.
    for (req_id, payload) in [
        ("req-syntax", b"{bad".as_slice()),
        (
            "req-dup-key",
            br#"{"kind":"work_get","kind":"work_get"}"#.as_slice(),
        ),
        ("req-nul", br#"{"kind":"work\u0000get"}"#.as_slice()),
        (
            "req-decode",
            br#"{"kind":"wrong","request_id":"req-decode"}"#.as_slice(),
        ),
    ] {
        let req_headers = dispatch_headers(&auth, "ide.work.get", req_id);
        assert_eq!(
            send_json_request("POST", DISPATCH_PATH, &req_headers, payload, true, None),
            (
                400,
                failure_envelope("work_failed", req_id, "invalid_request")
            )
        );
    }

    // Invalid Forge envelope version on dispatch.
    let bad_env = [
        ("Authorization", auth.as_str()),
        ("Forge-Envelope-Version", "2"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "ide.work.get"),
        ("Forge-Request-Id", "req-bad-env"),
    ];
    assert_eq!(
        send_json_request("POST", DISPATCH_PATH, &bad_env, b"{}", true, None),
        (
            400,
            failure_envelope("work_failed", "req-bad-env", "invalid_request")
        )
    );

    // Unknown actions under each API prefix and retired history destinations return 404 envelopes.
    for (destination, req_id, kind) in [
        ("ide.work.unknown", "req-work-404", "work_failed"),
        ("ci.jenkins.unknown", "req-jenkins-404", "jenkins_failed"),
        ("ide.usage.unknown", "req-usage-404", "usage_failed"),
        (
            "ide.chat.history.list",
            "req-history-404",
            "chat_history_failed",
        ),
    ] {
        let req_headers = dispatch_headers(&auth, destination, req_id);
        assert_eq!(
            send_json_request("POST", DISPATCH_PATH, &req_headers, b"{}", true, None),
            (404, failure_envelope(kind, req_id, "not_found"))
        );
    }

    // Valid Jenkins and Usage dispatches with absent optional providers return 503 unavailable.
    let jenkins_body: &[u8] = br#"{"project_alias":"homelab"}"#;
    let jenkins_len = jenkins_body.len().to_string();
    let mut jenkins_headers = dispatch_headers(&auth, "ci.jenkins.events.list", "req-jenkins-off");
    jenkins_headers.push(("Content-Type", "application/json; charset=utf-8"));
    jenkins_headers.push(("Content-Length", &jenkins_len));
    assert_eq!(
        send_request(
            "POST",
            DISPATCH_PATH,
            &jenkins_headers,
            Some(jenkins_body),
            true,
            None
        ),
        (
            503,
            failure_envelope("jenkins_failed", "req-jenkins-off", "unavailable")
        )
    );

    let usage_body =
        br#"{"kind":"usage_overview","request_id":"req-usage-off","project_alias":"homelab"}"#;
    let usage_headers = dispatch_headers(&auth, "ide.usage.overview", "req-usage-off");
    assert_eq!(
        send_json_request(
            "POST",
            DISPATCH_PATH,
            &usage_headers,
            usage_body,
            true,
            None
        ),
        (
            503,
            failure_envelope("usage_failed", "req-usage-off", "unavailable")
        )
    );

    // /v1/workspace rejects invalid transport headers and JSON before touching the DB socket.
    let ws_plain = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "text/plain"),
        ("Content-Length", "2"),
    ];
    assert_eq!(
        send_request("POST", "/v1/workspace", &ws_plain, Some(b"{}"), true, None),
        (415, json!({"error": "json_required"}))
    );
    let ws_chunked = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Content-Length", "2"),
        ("Transfer-Encoding", "chunked"),
    ];
    assert_eq!(
        send_request(
            "POST",
            "/v1/workspace",
            &ws_chunked,
            Some(b"{}"),
            true,
            None
        ),
        (413, json!({"error": "invalid_body_size"}))
    );
    let ws_auth = [("Authorization", auth.as_str())];
    assert_eq!(
        send_json_request("POST", "/v1/workspace", &ws_auth, b"{bad", true, None),
        (400, json!({"error": "invalid_workspace_json"}))
    );
}

#[test]
fn handle_connection_unknown_paths_and_incomplete_requests() {
    let auth = bearer_auth(FAKE_TOKEN);

    for (method, path) in [
        ("GET", "/unknown"),
        ("POST", "/v1/unknown"),
        ("GET", DISPATCH_PATH),
        ("GET", "/v1/workspace"),
        ("POST", "/v1/runs"),
        ("POST", "/v1/chat/completions"),
    ] {
        assert_eq!(
            send_request(method, path, &[("Authorization", &auth)], None, true, None),
            (404, json!({"error": "not_found"})),
            "expected 404 not_found for {method} {path}"
        );
    }

    assert_eq!(send_raw(b"GET /health HTTP/1.1\r\n", true, None), None);
}

#[test]
fn control_credential_is_confined_to_canonical_typed_control_commands() {
    let auth = bearer_auth("restricted-control-fixture");
    let post = |path, destination, body: Value| {
        let headers = [
            ("Authorization", auth.as_str()),
            ("Forge-Request-Id", "control-fixture"),
            ("Forge-Envelope-Version", "1"),
            ("Forge-Contract-Version", "1"),
            ("Forge-Destination", destination),
        ];
        send_json_request(
            "POST",
            path,
            &headers,
            &serde_json::to_vec(&body).unwrap(),
            true,
            None,
        )
        .0
    };
    let cancel = json!({"kind":"work_cancel","request_id":"control-fixture","project_alias":"homelab",
        "task_id":"00000000-0000-4000-a000-000000000001","expected_revision":1,"idempotency_key":"fixture"});
    assert_eq!(post("/v1/dispatch", "ide.work.cancel", cancel.clone()), 403);
    assert_eq!(
        post("/forge/v1/dispatch", "ide.work.submit", cancel.clone()),
        403
    );
    assert_eq!(
        post("/forge/v1/dispatch", "ide.work.plan.decide", cancel.clone()),
        400
    );
    // This fixture has no work database. Only an admitted control reaches that boundary.
    assert_eq!(post("/forge/v1/dispatch", "ide.work.cancel", cancel), 503);
}
