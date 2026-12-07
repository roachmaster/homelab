#[test]
fn mcp_presence_is_host_owned_optional_and_reader_failure_does_not_hide_catalog() {
    for enabled in [false, true] {
        let files = Files::new();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let presence = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut value = config(&files);
        let mut work = settings(&files, &upstream);
        if enabled {
            work.mcp_presence = Some(forge_portal_web::McpPresenceConfig {
                endpoint: presence.local_addr().unwrap(),
                token_file: work.token_file.clone(),
            });
        }
        value.work = Some(work);
        let host = host_with_config(value).0;
        let auth = authenticate(&host);
        let catalog = reply(
            "work_catalog",
            json!({"projects":[],"profiles":[],"worker_status":"ready","observed_at":STAMP,
            "mcp_presence":{"status":"available","report":{"version":1,"agents":[{"agent_id":"forged","label":"Forged client","state":"online","last_seen_at":STAMP}]}}}),
        );
        let mut expected = catalog.clone();
        expected["event"]
            .as_object_mut()
            .unwrap()
            .remove("mcp_presence");
        if enabled {
            expected["event"]["mcp_presence"] = json!({"status":"unavailable"});
        }
        // A stopped selected MCP reader is an unavailable observation, not offline.
        drop(presence);
        let worker = backend(upstream, vec![(200, catalog)]);
        assert_reply(
            &host,
            "ide.work.catalog",
            json!({"kind":"work_catalog","request_id":"request-1"}),
            &auth,
            200,
            expected,
        );
        worker.join().unwrap();
    }
}

#[test]
fn mcp_presence_selected_reader_gets_only_dedicated_bearer_and_projects_typed_data() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let presence = TcpListener::bind("127.0.0.1:0").unwrap();
    let token_file = files.0.join("presence.token");
    fs::write(&token_file, "b".repeat(64)).unwrap();
    fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600)).unwrap();
    let mut value = config(&files);
    let mut work = settings(&files, &upstream);
    work.mcp_presence = Some(forge_portal_web::McpPresenceConfig {
        endpoint: presence.local_addr().unwrap(),
        token_file,
    });
    value.work = Some(work);
    let host = host_with_config(value).0;
    let auth = authenticate(&host);
    let report = json!({"version":1,"agents":[{"agent_id":"dot","label":"Dot","state":"never","last_seen_at":null}]});
    let data = report.clone();
    let reader = thread::spawn(move || {
        let (mut socket, _) = presence.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "GET /internal/agent-presence HTTP/1.1\r\n");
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
            format!("Bearer {}", "b".repeat(64))
        );
        for forbidden in [
            "cookie",
            "origin",
            "cf-connecting-ip",
            "forge-target-node",
            "forge-destination",
        ] {
            assert!(!headers.contains_key(forbidden));
        }
        let body = serde_json::to_vec(&data).unwrap();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        socket.write_all(&body).unwrap();
    });
    let catalog = reply(
        "work_catalog",
        json!({"projects":[],"profiles":[],"worker_status":"ready","observed_at":STAMP}),
    );
    let mut expected = catalog.clone();
    expected["event"]["mcp_presence"] = json!({"status":"available","report":report});
    let worker = backend(upstream, vec![(200, catalog)]);
    assert_reply(
        &host,
        "ide.work.catalog",
        json!({"kind":"work_catalog","request_id":"request-1"}),
        &auth,
        200,
        expected,
    );
    reader.join().unwrap();
    worker.join().unwrap();
}

#[test]
fn recorded_cancellation_attribution_is_typed_and_rejects_invented_causes() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let events = reply(
        "work_events",
        json!({
            "project_alias":PROJECT,"task_id":TASK,"revision":2,"status":"cancelled",
            "events":[{"event_id":TASK,"correlation_id":OTHER,"sequence":1,
                "kind":"cancelled","created_at":STAMP,
                "attribution":{"actor":{"kind":"worker","id":"grok-primary"},
                    "cause":"workflow_cancelled","detail":"Recorded stop <safe text>."}}],
            "next_sequence":1
        }),
    );
    let mut invalid = events.clone();
    invalid["event"]["events"][0]["attribution"]["cause"] = json!("invented");
    let worker = backend(upstream, vec![(200, events.clone()), (200, invalid)]);
    assert_reply(
        &host,
        "ide.work.events",
        task_request("work_events"),
        &auth,
        200,
        events,
    );
    assert_reply(
        &host,
        "ide.work.events",
        task_request("work_events"),
        &auth,
        503,
        failure("unavailable"),
    );
    worker.join().unwrap();
}

#[test]
fn defect_submission_and_filtered_portal_projection_use_the_normal_relay() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let mut metadata = json!({"summary":"Opening fails", "location":{"repo_path":"src/editor.rs","function":"open","commit":"a".repeat(40)},
        "observed_behavior":"Document stays closed","expected_behavior":"Document opens", "severity":"high", "evidence":"Failing regression"});
    metadata["evidence"] = json!("e".repeat(8192));
    let mut task = summary();
    task["task_kind"] = json!("defect");
    task["defect"] = metadata.clone();
    let response = reply(
        "work_listed",
        json!({"project_alias":PROJECT,"tasks":[task],"next_cursor":null}),
    );
    let worker = backend(
        upstream,
        vec![
            (202, receipt()),
            (200, response.clone()),
            (200, response.clone()),
        ],
    );
    let mut request = submit();
    request["defect_metadata_version"] = json!(1);
    request["task_kind"] = json!("defect");
    request["defect"] = metadata;
    request["prompt"] = json!("p".repeat(8192));
    assert!(serde_json::to_vec(&request).unwrap().len() > 16_384);
    let mut malformed = request.clone();
    malformed["defect"]["severity"] = json!("urgent");
    assert_reply(
        &host,
        "ide.work.submit",
        malformed,
        &auth,
        400,
        reply(
            "work_failed",
            json!({"code":"invalid_request", "reason":"defect.fields"}),
        ),
    );
    assert_reply(&host, "ide.work.submit", request, &auth, 202, receipt());
    let mut list = common("work_list");
    list["defect_metadata_version"] = json!(1);
    list["task_kind_filter"] = json!("defect");
    assert_reply(&host, "ide.work.list", list.clone(), &auth, 200, response);
    list["task_kind_filter"] = json!("feature");
    assert_reply(
        &host,
        "ide.work.list",
        list,
        &auth,
        503,
        failure("unavailable"),
    );
    worker.join().unwrap();
}

#[test]
fn defect_metadata_negotiation_preserves_legacy_raw_reply_and_selects_header_per_request() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let legacy = opened();
    let mut current = legacy.clone();
    current["event"]["task"]["task_kind"] = json!("feature");
    current["event"]["task"]["defect"] = Value::Null;
    current["event"]["task"]["filed_defects"] = json!([]);
    let worker = backend(
        upstream,
        vec![(200, legacy.clone()), (200, current.clone())],
    );
    assert_reply(
        &host,
        "ide.work.get",
        task_request("work_get"),
        &auth,
        200,
        legacy,
    );
    let mut selected = task_request("work_get");
    selected["defect_metadata_version"] = json!(1);
    assert_reply(&host, "ide.work.get", selected, &auth, 200, current);
    worker.join().unwrap();
}

#[test]
fn invalid_defect_negotiation_fails_before_backend_effects() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    for value in [Value::Null, json!(true), json!("1"), json!(0), json!(2)] {
        let mut request = task_request("work_get");
        request["defect_metadata_version"] = value;
        assert_reply(
            &host,
            "ide.work.get",
            request,
            &auth,
            400,
            failure("invalid_request"),
        );
    }
    let original = task_request("work_get");
    let encoded = original.to_string();
    let duplicate = format!(
        "{{\"defect_metadata_version\":1,\"defect_metadata_version\":1,{}",
        &encoded[1..]
    );
    let wire = post(&host, "ide.work.get", original, &auth);
    let (headers, _) = wire.split_once("\r\n\r\n").unwrap();
    let headers = headers.replace(
        &format!("Content-Length: {}", encoded.len()),
        &format!("Content-Length: {}", duplicate.len()),
    );
    let response = exchange(&host, format!("{headers}\r\n\r\n{duplicate}"));
    assert!(response.starts_with("HTTP/1.1 400 "), "{response}");
    no_calls(&upstream);
}

fn author_catalog() -> Value {
    let policy = |author: &str, digest: &str, id: &str| {
        json!({
            "author_profile": author,
            "reviewer_profile": "codex-review",
            "policy_digest": digest.repeat(64),
            "policy_id": id,
            "policy_generation": 1,
            "max_plan_revisions": 20,
            "max_code_revisions": 20,
            "auto_merge": true
        })
    };
    reply(
        "work_catalog",
        json!({
            "projects": [{
                "alias": PROJECT,
                "label": "Coding",
                "base_revision": "a".repeat(40),
                "workflow": policy("grok-primary", "d", TASK),
                "workflow_options": [policy("agy-plan-v1", "c", OTHER)]
            }],
            "profiles": [
                {"alias":"grok-primary","label":"Grok","backend":"grok","model":"fixture","modes":["plan","implement"]},
                {"alias":"agy-plan-v1","label":"Gemini","backend":"antigravity","model":"fixture","modes":["plan","implement"]},
                {"alias":"codex-review","label":"Codex","backend":"codex","model":"fixture","modes":["review"]}
            ],
            "worker_status":"ready",
            "observed_at":STAMP
        }),
    )
}

#[test]
fn extra_authors_are_read_negotiated_grant_filtered_and_selected_submit_is_relayed_exactly() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut value = config(&files);
    let mut grants = settings(&files, &upstream);
    grants
        .allowed_profiles
        .extend(["grok-primary".into(), "codex-review".into()]);
    grants
        .allowed_modes
        .extend([WorkMode::Implement, WorkMode::Review]);
    value.work = Some(grants);
    let host = host_with_config(value).0;
    let auth = authenticate(&host);
    let catalog = author_catalog();
    let mut legacy = catalog.clone();
    legacy["event"]["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("workflow_options");
    let worker = backend(
        upstream,
        vec![
            (200, catalog.clone()),
            (200, catalog.clone()),
            (202, receipt()),
        ],
    );
    assert_reply(
        &host,
        "ide.work.catalog",
        json!({"kind":"work_catalog","request_id":"request-1"}),
        &auth,
        200,
        legacy,
    );
    assert_reply(
        &host,
        "ide.work.catalog",
        json!({"kind":"work_catalog","request_id":"request-1","workflow_options_version":1}),
        &auth,
        200,
        catalog,
    );
    let mut selected = submit();
    selected["workflow_policy_digest"] = json!("c".repeat(64));
    selected["workflow_policy_id"] = json!(OTHER);
    assert_reply(
        &host,
        "ide.work.submit",
        selected.clone(),
        &auth,
        202,
        receipt(),
    );
    let calls = worker.join().unwrap();
    assert!(calls[0].get("workflow_options_version").is_none());
    assert_eq!(calls[1]["workflow_options_version"], 1);
    assert_eq!(
        calls[2], selected,
        "host retains selected policy id, digest and author without default substitution"
    );
}

#[test]
fn extra_authors_require_granted_roles_and_catalog_fallback_is_one_read_only_on_explicit_invalid_request(
) {
    for refused in ["author", "reviewer", "mode"] {
        let files = Files::new();
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut value = config(&files);
        let mut grants = settings(&files, &upstream);
        grants.allowed_profiles = vec![
            "grok-primary".into(),
            "agy-plan-v1".into(),
            "codex-review".into(),
        ];
        grants.allowed_modes = vec![WorkMode::Plan, WorkMode::Implement, WorkMode::Review];
        if refused == "author" {
            grants.allowed_profiles.retain(|p| p != "agy-plan-v1");
        }
        if refused == "reviewer" {
            grants.allowed_profiles.retain(|p| p != "codex-review");
        }
        if refused == "mode" {
            grants.allowed_modes.retain(|m| *m != WorkMode::Implement);
        }
        value.work = Some(grants);
        let host = host_with_config(value).0;
        let auth = authenticate(&host);
        let catalog = author_catalog();
        let worker = backend(upstream, vec![(200, catalog)]);
        let result = exchange(
            &host,
            post(
                &host,
                "ide.work.catalog",
                json!({"kind":"work_catalog","request_id":"request-1","workflow_options_version":1}),
                &auth,
            ),
        );
        assert!(result.starts_with("HTTP/1.1 200"));
        let body: Value = serde_json::from_str(result.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(body["event"]["projects"][0]
            .get("workflow_options")
            .is_none());
        assert_eq!(worker.join().unwrap().len(), 1);
    }
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    let legacy = reply(
        "work_catalog",
        json!({"projects":[],"profiles":[],"worker_status":"unknown","observed_at":null}),
    );
    let worker = backend(
        upstream,
        vec![(400, failure("invalid_request")), (200, legacy.clone())],
    );
    assert_reply(
        &host,
        "ide.work.catalog",
        json!({"kind":"work_catalog","request_id":"request-1","workflow_options_version":1}),
        &auth,
        200,
        legacy,
    );
    let calls = worker.join().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["workflow_options_version"], 1);
    assert!(calls[1].get("workflow_options_version").is_none());
    assert!(calls.iter().all(|call| call["kind"] == "work_catalog"));
}

#[test]
fn invalid_catalog_negotiation_has_zero_upstream_calls_and_outages_are_not_retried() {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    for version in [json!(null), json!(true), json!(2), json!("1")] {
        assert_reply(
            &host,
            "ide.work.catalog",
            json!({
                "kind":"work_catalog", "request_id":"request-1", "workflow_options_version":version
            }),
            &auth,
            400,
            failure("invalid_request"),
        );
    }
    upstream.set_nonblocking(true).unwrap();
    assert!(
        matches!(upstream.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    upstream.set_nonblocking(false).unwrap();
    let worker = backend(upstream, vec![(503, failure("unavailable"))]);
    assert_reply(
        &host,
        "ide.work.catalog",
        json!({
            "kind":"work_catalog", "request_id":"request-1", "workflow_options_version":1
        }),
        &auth,
        503,
        failure("unavailable"),
    );
    assert_eq!(worker.join().unwrap().len(), 1);
}
