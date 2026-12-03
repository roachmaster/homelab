//! Inference request admission before accessing the store.

use super::*;

const RUN: &str = "00000000-0000-4000-8000-000000000001";

fn services(model: Option<&str>) -> Services {
    let mut workspace = forge_postgres::PgConfig::new("coverage-fixture");
    workspace.host = "/owned-fixture/nonexistent-database-socket".into();
    Services {
        workspace,
        inference_model: model.map(str::to_owned),
        work: None,
        jenkins: None,
        usage: None,
    }
}

fn request(method: &str, path: &str) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: Vec::new(),
        body: b"{}".to_vec(),
        body_headers_ok: true,
        body_error: None,
    }
}

fn assert_rejected(services: &Services, request: &Request, status: u16, code: &str) {
    match route(services, request) {
        Some(Err(WorkError::Rejected {
            status: found,
            code: reason,
        })) => {
            assert_eq!((found, reason.as_str()), (status, code));
        }
        other => panic!("expected a typed admission rejection, got {other:?}"),
    }
}

#[test]
fn route_selects_only_the_enabled_inference_surface() {
    assert!(route(&services(None), &request("POST", "/v1/runs")).is_none());
    let enabled = services(Some("fixture-model"));
    for (method, path) in [
        ("POST", "/v1/models"),
        ("DELETE", "/v1/runs"),
        ("GET", "/v1/runs/not-a-run"),
        ("GET", "/v1/runs/xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"),
        (
            "GET",
            "/v1/runs/00000000-0000-4000-8000-000000000001?after=0",
        ),
    ] {
        assert!(route(&enabled, &request(method, path)).is_none());
    }
}

#[test]
fn submits_reject_http_framing_and_idempotency_errors_before_persistence() {
    let enabled = services(Some("fixture-model"));
    let mut submit = request("POST", "/v1/runs");
    submit.body_error = Some((413, "invalid_body_size"));
    assert_rejected(&enabled, &submit, 413, "invalid_body_size");

    submit.body_error = None;
    submit.body = vec![b' '; 128 * 1024 + 1];
    assert_rejected(&enabled, &submit, 413, "invalid_body_size");

    submit.body = b"{}".to_vec();
    submit.body_headers_ok = false;
    assert_rejected(&enabled, &submit, 400, "invalid_request");
    submit.body_headers_ok = true;
    submit.body = b"not-json".to_vec();
    assert_rejected(&enabled, &submit, 400, "invalid_request");

    let mut sync = request("POST", "/v1/chat/completions");
    sync.headers = vec![
        ("Idempotency-Key".into(), "fixture-a".into()),
        ("idempotency-key".into(), "fixture-b".into()),
    ];
    assert_rejected(&enabled, &sync, 400, "invalid_request_id");
}

#[test]
fn event_cursor_limits_are_enforced_by_the_real_route() {
    let enabled = services(Some("fixture-model"));
    for query in [
        "after",
        "after=",
        "after=-1",
        "after=9223372036854775808",
        "after=1&after=2",
        "wait=21",
        "wait=2&wait=3",
        "unknown=1",
    ] {
        let lookup = request("GET", &format!("/v1/runs/{RUN}/events?{query}"));
        assert_rejected(&enabled, &lookup, 400, "invalid_event_cursor");
    }
    assert_eq!(cursor("").unwrap(), (0, 0));
    assert_eq!(cursor("wait=20&after=42").unwrap(), (42, 20));
}
