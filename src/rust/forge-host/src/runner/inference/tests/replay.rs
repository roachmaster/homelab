//! Inference admission, completion and replay through a scripted I/O adapter.

use super::super::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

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

enum Step {
    Submit { sync: bool },
    Lookup { after: Option<i64>, page: Value },
}

struct InferenceFixture {
    steps: RefCell<VecDeque<Step>>,
    elapsed: Cell<Duration>,
    started: Instant,
}

impl InferenceFixture {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: RefCell::new(steps.into_iter().collect()),
            elapsed: Cell::default(),
            started: Instant::now(),
        }
    }

    fn request(&self, request: &Request) -> Result<(u16, Value), WorkError> {
        let result = route_with(self, request, "fixture-model").expect("recognized route");
        assert!(self.steps.borrow().is_empty(), "unconsumed fixture calls");
        result
    }
}

impl InferenceIo for InferenceFixture {
    fn submit(
        &self,
        body: &Value,
        key: Option<&str>,
        default: &str,
        sync: bool,
    ) -> Result<Value, WorkError> {
        let Some(Step::Submit { sync: expected }) = self.steps.borrow_mut().pop_front() else {
            panic!("unexpected inference submission");
        };
        assert_eq!(sync, expected);
        assert_eq!(default, "fixture-model");
        assert_eq!(key, Some("fixture-idempotency"));
        assert_eq!(
            *body,
            json!({"messages":[{"role":"user","content":"hello"}]})
        );
        Ok(json!({"run_id":RUN,"status":"queued"}))
    }

    fn lookup(&self, id: &str, after: Option<i64>) -> Result<Value, WorkError> {
        let Some(Step::Lookup {
            after: expected,
            page,
        }) = self.steps.borrow_mut().pop_front()
        else {
            panic!("unexpected inference lookup");
        };
        assert_eq!(id, RUN);
        assert_eq!(after, expected);
        Ok(page)
    }

    fn now(&self) -> Instant {
        self.started + self.elapsed.get()
    }

    fn sleep(&self, duration: Duration) {
        assert!(!duration.is_zero());
        assert!(duration <= Duration::from_millis(250));
        self.elapsed.set(self.elapsed.get() + duration);
    }
}

fn submit(path: &str) -> Request {
    let mut request = request("POST", path);
    request.headers = vec![("Idempotency-Key".into(), "fixture-idempotency".into())];
    request.body = br#"{"messages":[{"role":"user","content":"hello"}]}"#.to_vec();
    request
}

#[test]
fn asynchronous_submission_returns_its_admitted_identity_without_polling() {
    let io = InferenceFixture::new([Step::Submit { sync: false }]);
    let (status, body) = io.request(&submit("/v1/runs")).unwrap();
    assert_eq!(status, 202);
    assert_eq!(body, json!({"run_id":RUN,"status":"queued"}));
    assert_eq!(io.elapsed.get(), Duration::ZERO);
}

#[test]
fn synchronous_submission_maps_completion_and_output_limit_after_a_poll() {
    let io = InferenceFixture::new([
        Step::Submit { sync: true },
        Step::Lookup {
            after: None,
            page: json!({"status":"running"}),
        },
        Step::Lookup {
            after: None,
            page: json!({"status":"completed","answer":"partial \n","model":"fixture-model","finish_reason":"length"}),
        },
    ]);
    let (status, body) = io.request(&submit("/v1/chat/completions")).unwrap();
    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({"run_id":RUN,"model":"fixture-model","choices":[{
            "message":{"role":"assistant","content":"partial\n\n[Answer cut off at the output limit.]"},
            "finish_reason":"length"
        }]})
    );
    assert_eq!(io.elapsed.get(), Duration::from_millis(250));
}

#[test]
fn synchronous_submission_reports_terminal_failure_and_bounded_pending() {
    let io = InferenceFixture::new([
        Step::Submit { sync: true },
        Step::Lookup {
            after: None,
            page: json!({"status":"cancelled"}),
        },
    ]);
    let (status, body) = io.request(&submit("/v1/chat/completions")).unwrap();
    assert_eq!(
        (status, body),
        (502, json!({"run_id":RUN,"error":"cancelled"}))
    );

    let pending =
        std::iter::once(Step::Submit { sync: true }).chain((0..=52).map(|_| Step::Lookup {
            after: None,
            page: json!({"status":"running"}),
        }));
    let io = InferenceFixture::new(pending);
    let (status, body) = io.request(&submit("/v1/chat/completions")).unwrap();
    assert_eq!(
        (status, body),
        (504, json!({"run_id":RUN,"error":"reply_pending"}))
    );
    assert_eq!(io.elapsed.get(), Duration::from_secs(13));
}

#[test]
fn event_replay_preserves_the_cursor_and_ends_on_event_or_terminal_run() {
    for page in [
        json!({"status":"running","events":[{"sequence":8}]}),
        json!({"status":"failed","events":[]}),
    ] {
        let io = InferenceFixture::new([
            Step::Lookup {
                after: Some(7),
                page: json!({"status":"running","events":[]}),
            },
            Step::Lookup {
                after: Some(7),
                page: page.clone(),
            },
        ]);
        let request = request("GET", &format!("/v1/runs/{RUN}/events?after=7&wait=2"));
        assert_eq!(io.request(&request).unwrap(), (200, page));
        assert_eq!(io.elapsed.get(), Duration::from_millis(250));
    }
}
