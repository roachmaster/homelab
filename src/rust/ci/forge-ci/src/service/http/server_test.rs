use super::*;
use crate::service::boot::register;
use crate::service::config::ServiceConfig;
use forge_ci_common::pipeline_policy::PipelineScope;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::MemoryFsClient;
use forge_clients::process::MemoryProcessSession;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn raw_http(addr: SocketAddr, req: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, head.to_string(), body.to_string())
}

#[test]
fn dispatch_decoder_preserves_typed_arguments_for_each_destination() {
    let cases = [
        (
            ROUTE_SUBMIT,
            json!({"action_id":"fixture-action","branch_scope":"main"}),
            CiServicePayload::Submit(SubmitArgs {
                action_id: "fixture-action".into(),
                branch_scope: "main".into(),
                verification_profile: NATIVE_PROFILE.into(),
                gate_manifest_sha256: None,
            }),
        ),
        (
            ROUTE_STATUS,
            json!({"run_number":14}),
            CiServicePayload::Status(RunLookupArgs {
                run_number: Some(14),
                action_id: None,
            }),
        ),
        (
            ROUTE_RESULT,
            json!({"action_id":"fixture-action","include_output":false}),
            CiServicePayload::Result(ResultLookupArgs {
                run_number: None,
                action_id: Some("fixture-action".into()),
                include_output: false,
            }),
        ),
        (
            ROUTE_CANCEL,
            json!({"destination":ROUTE_CANCEL,"payload":{"kind":"cancel","run_number":14}}),
            CiServicePayload::Cancel(RunLookupArgs {
                run_number: Some(14),
                action_id: None,
            }),
        ),
        (
            ROUTE_HISTORY,
            json!({"limit":12,"branch_scope":"main","status":"failed"}),
            CiServicePayload::History(HistoryQueryArgs {
                limit: Some(12),
                branch_scope: Some("main".into()),
                status: Some(RunStatus::Failed),
            }),
        ),
        (
            ROUTE_PIPELINE_PLAN,
            json!({"scope":"main"}),
            CiServicePayload::PipelinePlan(PipelinePlanArgs {
                scope: PipelineScope::Main,
            }),
        ),
    ];
    for (destination, body, expected) in cases {
        let raw = serde_json::to_vec(&body).unwrap();
        assert_eq!(
            decode_dispatch_payload(destination, &raw),
            Ok(expected),
            "{destination}"
        );
    }
}

#[test]
fn dispatch_decoder_rejects_ambiguous_bodies_and_malformed_arguments() {
    for (destination, raw, expected_status, expected_detail) in [
        (ROUTE_STATUS, "", 400, "invalid_request_body"),
        (
            ROUTE_STATUS,
            r#"{"payload":{"run_number":1,"run_number":2}}"#,
            400,
            "invalid_strict_json",
        ),
        (
            ROUTE_STATUS,
            r#"{"action_id":"escaped\u0000nul"}"#,
            400,
            "invalid_request_body",
        ),
        (
            ROUTE_STATUS,
            "{\"action_id\":\"raw\0nul\"}",
            400,
            "invalid_strict_json",
        ),
        (
            ROUTE_STATUS,
            r#"{"destination":"ci.verifier.cancel","payload":{"run_number":1}}"#,
            400,
            "destination_body_mismatch",
        ),
        (
            ROUTE_STATUS,
            r#"{"kind":"cancel","run_number":1}"#,
            400,
            "payload kind cancel conflicts",
        ),
        (
            ROUTE_STATUS,
            r#"{"run_number":"1"}"#,
            400,
            "invalid status payload",
        ),
        ("ci.nonexistent", "{}", 404, "unknown destination"),
    ] {
        let (status, detail) = decode_dispatch_payload(destination, raw.as_bytes()).unwrap_err();
        assert_eq!(status, expected_status, "{raw:?}");
        assert!(detail.starts_with(expected_detail), "{raw:?}: {detail}");
    }

    assert_eq!(
        decode_dispatch_payload(ROUTE_STATUS, &vec![b' '; MAX_BODY_BYTES + 1]),
        Err((400, "invalid_request_body".into()))
    );
}

#[test]
fn forge_dispatch_headers_require_unique_and_well_formed_metadata() {
    let base: Headers = [
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", ROUTE_PIPELINE_PLAN),
        ("Forge-Request-Id", "request-1"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect();
    assert_eq!(
        validate_dispatch_headers(&base),
        Ok((ROUTE_PIPELINE_PLAN.into(), "request-1".into(), None))
    );
    for (name, value, error) in [
        (
            "forge-envelope-version",
            "1",
            "unsupported_envelope_version",
        ),
        ("forge-destination", ROUTE_STATUS, "invalid_destination"),
        ("forge-request-id", "request-2", "invalid_request_id"),
        (
            "forge-correlation-id",
            "bad,correlation",
            "invalid_correlation_id",
        ),
        ("forge-extra", "unexpected", "invalid_forge_header"),
    ] {
        let mut headers = base.clone();
        headers.push((name.into(), value.into()));
        assert_eq!(validate_dispatch_headers(&headers), Err(error), "{name}");
    }
    let mut headers = base;
    headers.push(("Forge-Correlation-Id".into(), "flow-1".into()));
    assert_eq!(
        validate_dispatch_headers(&headers),
        Ok((
            ROUTE_PIPELINE_PLAN.into(),
            "request-1".into(),
            Some("flow-1".into())
        ))
    );
    headers.push(("forge-correlation-id".into(), "flow-2".into()));
    assert_eq!(
        validate_dispatch_headers(&headers),
        Err("invalid_correlation_id")
    );
}

#[test]
fn planning_role_serves_authenticated_plans_and_rejects_execution_without_a_worker() {
    let token = "test-bearer-token-0123456789";
    let mut config = ServiceConfig::default_for_state_dir("/unused-ci-state", token);
    config.bind_addr.set_port(0);
    config.mode = ServiceMode::Planning;
    config.check_command.clear();
    let frozen = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register(config).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), clients), service) = frozen.into_factories();
    let runtime = service.bind(clients.create().unwrap()).create().unwrap();
    let addr = runtime.bound_addr();
    let dispatch = |auth: &str, destination: &str, body: &str| {
        raw_http(addr, &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\n{auth}Forge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {destination}\r\nForge-Request-Id: plan-test\r\nForge-Correlation-Id: plan-session\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
        ))
    };
    let auth = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(
        dispatch("", ROUTE_PIPELINE_PLAN, r#"{"scope":"main"}"#).0,
        401
    );
    assert_eq!(
        dispatch(&auth, ROUTE_PIPELINE_PLAN, r#"{"scope":"release"}"#).0,
        400
    );
    let (status, _, body) = dispatch(&auth, ROUTE_PIPELINE_PLAN, r#"{"scope":"branch"}"#);
    assert_eq!(status, 200);
    let response = strict_parse(body.as_bytes()).unwrap();
    assert_eq!(response["destination"], ROUTE_PIPELINE_PLAN);
    assert_eq!(response["request_id"], "plan-test");
    assert_eq!(response["correlation_id"], "plan-session");
    assert_eq!(response["payload"]["profile"], PIPELINE_PROFILE);
    let gates = response["payload"]["plan"]["gates"].as_array().unwrap();
    assert_eq!(gates.last().unwrap()["parameters"]["exclusive_percent"], 85);

    let (status, _, body) = dispatch(
        &auth,
        ROUTE_SUBMIT,
        r#"{"action_id":"00000000-0000-4000-8000-000000000001","branch_scope":"main"}"#,
    );
    assert_eq!(status, 409);
    assert!(body.contains("verification is disabled in planning mode"));
    assert_eq!(runtime.engine().stats().next_run_number, 1);

    let (status, _, body) = raw_http(
        addr,
        &format!("GET /readyz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    );
    assert_eq!(status, 200);
    assert_eq!(
        strict_parse(body.as_bytes()).unwrap(),
        json!({"ready": true})
    );
    let (status, _, body) = raw_http(
        addr,
        &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n"),
    );
    assert_eq!(status, 200);
    let health = strict_parse(body.as_bytes()).unwrap();
    assert_eq!(health["mode"], "planning");
    assert_eq!(health["pipeline_plan_profile"], PIPELINE_PROFILE);
    assert_eq!(health["verification_profile"], Value::Null);
}

#[test]
fn enforces_loopback_bearer_auth_405_unknown_headers_and_escaped_html_history() {
    let token = "test-bearer-token-0123456789";
    let mem_fs = MemoryFsClient::new();
    let mem_proc = MemoryProcessSession::new();
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem_fs))
        .with_process_session(CoreMode::Memory(mem_proc));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let mut cfg = ServiceConfig::default_for_state_dir("/var/lib/forge-ci-service", token);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let engine = SupervisorEngine::start(cfg, facade).unwrap();
    let (listener, addr) =
        bind_loopback(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let srv_eng = Arc::clone(&engine);
    let srv_tok = Arc::new(token.to_string());
    let server = thread::spawn(move || serve(listener, srv_eng, srv_tok, srv_stop));

    // Missing bearer token -> 401.
    let (st, _, _) = raw_http(
        addr,
        &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    );
    assert_eq!(st, 401);

    // Wrong HTTP method on /forge/v1/dispatch -> 405 with Allow: POST.
    let (st, head, _) = raw_http(
        addr,
        &format!(
            "GET /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(st, 405);
    assert!(head.contains("Allow: POST"));

    // Duplicate Authorization header on /forge/v1/dispatch -> 401.
    let (st, _, _) = raw_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(st, 401);

    // HTML build history escaping check.
    let (st, head, body) = raw_http(
        addr,
        &format!(
            "GET /v1/history HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(st, 200);
    assert!(head.contains("text/html"));
    assert!(body.contains("Forge CI Verifier History"));

    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
    engine.stop();
}

#[test]
fn order2_dispatch_executes_the_configured_verifier_and_binds_the_receipt() {
    use crate::verifier::{order2, order2_fixture_receipt};
    use forge_ci_common::order2::{Candidate, Outcome, Receipt, DESTINATION, KIND};
    use forge_clients::process::boot::memory::MemoryProcessClient;

    let token = "test-bearer-token-0123456789";
    let process = MemoryProcessClient::new();
    let candidate = Candidate {
        oid: "a".repeat(40),
        tree: "b".repeat(40),
    };
    let mut config = ServiceConfig::default_for_state_dir("/unused-ci-state", token);
    config.bind_addr.set_port(0);
    config.mode = ServiceMode::Planning;
    config.check_command.clear();
    config.order2_command = Some("/trusted/order2-check".into());
    let frozen = Registry::new()
        .register(
            register_clients(FacadeConfig::empty().with_process(CoreMode::Memory(process.clone())))
                .unwrap(),
        )
        .unwrap()
        .register(register(config).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), clients), service) = frozen.into_factories();
    let runtime = service.bind(clients.create().unwrap()).create().unwrap();
    let addr = runtime.bound_addr();
    let body = json!({"kind": KIND, "candidate": candidate}).to_string();
    let dispatch = |auth: &str| {
        raw_http(addr, &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {DESTINATION}\r\nForge-Request-Id: order2-test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
        ))
    };
    assert_eq!(dispatch("wrong-token").0, 401);
    assert!(process.recorded_requests().is_empty());

    let native_process = MemoryProcessClient::new();
    let launcher_args = [candidate.oid.clone(), candidate.tree.clone()];
    let mut usage_output = Vec::new();
    assert!(order2::launch(&launcher_args[..1], &native_process, &mut usage_output).is_err());
    assert!(usage_output.is_empty());
    assert!(native_process.recorded_requests().is_empty());

    let mut pass = None;
    for exit in [0, 1, order2::ERROR_EXIT] {
        let (native_exit, native_stdout) = order2_fixture_receipt(candidate.clone(), exit);
        native_process.push_exit(native_exit, native_stdout, []);
        let mut stdout = Vec::new();
        let launcher_exit = order2::launch(&launcher_args, &native_process, &mut stdout)
            .unwrap_or(order2::ERROR_EXIT);
        assert_eq!(launcher_exit, exit);
        if exit == order2::ERROR_EXIT {
            assert!(stdout.is_empty());
            process.push_exit(exit, stdout, []);
            assert_eq!(dispatch(token).0, 503);
            continue;
        }
        let receipt: Receipt = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(receipt.candidate, candidate);
        if exit == 0 {
            assert_eq!(receipt.outcome, Outcome::Pass);
            pass = Some(receipt.clone());
        } else {
            let Outcome::Fail {
                repro_target,
                summary,
                artifact_sha256,
            } = &receipt.outcome
            else {
                panic!("expected structured failure");
            };
            assert!(!repro_target.is_empty());
            assert!(summary.contains("exited with status 1"));
            assert_eq!(artifact_sha256.len(), 64);
        }
        process.push_exit(exit, stdout, []);
        let (status, _, response) = dispatch(token);
        assert_eq!(status, 200, "{response}");
        let response = strict_parse(response.as_bytes()).unwrap();
        assert_eq!(response["payload"]["receipt"], json!(receipt));
    }
    for request in native_process.recorded_requests() {
        assert_eq!(
            request.argv,
            [
                "/usr/bin/sudo",
                "-n",
                "--",
                "/usr/local/libexec/forge-native-ci-check",
                "--order2",
                &candidate.oid,
                &candidate.tree,
            ]
        );
    }
    let pass = pass.unwrap();
    let mut wrong_candidate = pass.clone();
    wrong_candidate.candidate.tree = "c".repeat(40);
    for (exit, receipt) in [(1, pass), (0, wrong_candidate)] {
        process.push_exit(exit, serde_json::to_vec(&receipt).unwrap(), []);
        assert_eq!(dispatch(token).0, 503);
    }
    let requests = process.recorded_requests();
    assert_eq!(requests.len(), 5);
    for request in requests {
        assert_eq!(
            request.argv,
            ["/trusted/order2-check", &candidate.oid, &candidate.tree]
        );
    }
}
