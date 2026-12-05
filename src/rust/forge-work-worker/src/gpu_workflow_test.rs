use super::*;
use std::collections::VecDeque;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

const FIRST_MODEL: &str = "gpt-oss-20b";
const NEXT_MODEL: &str = "qwen2.5-coder-7b";
const RUN: &str = "fixture-run";
const ATTEMPT: &str = "fixture-attempt";
const TOKEN: &str = "local-fixture-token";
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(3);
type InferenceResult = Result<(String, Value, String), ModelError>;

fn job(model: &str) -> GpuJob {
    GpuJob {
        run_id: RUN.into(),
        attempt_token: ATTEMPT.into(),
        model: model.into(),
        messages: json!([{"role": "user", "content": "Summarize the fixture"}]),
        max_tokens: json!(32),
        temperature: json!(0.25),
        allow_partial: true,
        mail_profile: None,
    }
}

fn request(model: &str) -> Value {
    json!({
        "model": model, "messages": job(model).messages,
        "max_tokens": 32, "temperature": 0.25, "stream": false,
    })
}

fn answer() -> (String, Value, String) {
    (
        "fixture answer".into(),
        json!({"prompt_tokens": 8, "completion_tokens": 3, "total_tokens": 11, "internal": 99}),
        "stop".into(),
    )
}

fn published_answer() -> Value {
    json!({
        "answer": "fixture answer", "usage": {"prompt_tokens": 8, "completion_tokens": 3, "total_tokens": 11},
        "finish_reason": "stop",
    })
}

enum StoreStep {
    Advertise(&'static str, bool, Result<(), WorkerError>),
    Next(Vec<&'static str>, Option<&'static str>),
    Claim(&'static str, Option<Box<GpuJob>>),
    Renew(Option<Receiver<()>>, Result<bool, WorkerError>),
    Publish(Value, Result<(), WorkerError>),
    Wait(Box<dyn FnOnce() + Send>),
}

#[derive(Clone)]
struct ScriptedStore(Arc<Mutex<VecDeque<StoreStep>>>);

impl ScriptedStore {
    fn new(steps: impl IntoIterator<Item = StoreStep>) -> Self {
        Self(Arc::new(Mutex::new(steps.into_iter().collect())))
    }

    fn next(&self, call: &str) -> StoreStep {
        lock(&self.0)
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected store {call}"))
    }

    fn assert_complete(&self) {
        assert!(lock(&self.0).is_empty(), "unused store operations");
    }
}

impl GpuStorePort for ScriptedStore {
    fn advertise(&mut self, model: &str, ready: bool) -> Result<(), WorkerError> {
        let StoreStep::Advertise(expected_model, expected_ready, result) = self.next("advertise")
        else {
            panic!("advertise was out of sequence");
        };
        assert_eq!((model, ready), (expected_model, expected_ready));
        result
    }

    fn next_model(&mut self, models: &[String]) -> Result<Option<String>, WorkerError> {
        let StoreStep::Next(expected, selected) = self.next("next_model") else {
            panic!("model selection was out of sequence");
        };
        assert_eq!(models, expected);
        Ok(selected.map(str::to_string))
    }

    fn claim(&mut self, model: &str) -> Result<Option<GpuJob>, WorkerError> {
        let StoreStep::Claim(expected, response) = self.next("claim") else {
            panic!("claim was out of sequence");
        };
        assert_eq!(model, expected);
        Ok(response.map(|job| *job))
    }

    fn renew(&mut self, run: &str, attempt: &str) -> Result<bool, WorkerError> {
        let StoreStep::Renew(started, result) = self.next("renew") else {
            panic!("renew was out of sequence");
        };
        assert_eq!((run, attempt), (RUN, ATTEMPT));
        if let Some(started) = started {
            started
                .recv_timeout(FIXTURE_TIMEOUT)
                .expect("inference must begin before renewal");
        }
        result
    }

    fn publish(&mut self, run: &str, attempt: &str, outcome: &Value) -> Result<(), WorkerError> {
        let StoreStep::Publish(expected, result) = self.next("publish") else {
            panic!("publication was out of sequence");
        };
        assert_eq!((run, attempt), (RUN, ATTEMPT));
        assert_eq!(outcome, &expected);
        result
    }

    fn wait(&mut self, seconds: f64) {
        assert_eq!(seconds, SCAN_SECONDS);
        let StoreStep::Wait(action) = self.next("wait") else {
            panic!("wait was out of sequence");
        };
        action();
    }
}

enum ModelStep {
    Ready(Result<Option<String>, ModelError>),
    Load(&'static str, Result<(), ModelError>),
    Generate(&'static str, Value, bool, InferenceResult),
    Suspend(&'static str, Sender<()>, Receiver<()>),
}

struct ScriptedModel {
    steps: Mutex<VecDeque<ModelStep>>,
    interrupt: Mutex<Option<Sender<()>>>,
    exited_after_stop: AtomicBool,
}

impl ScriptedModel {
    fn new(steps: impl IntoIterator<Item = ModelStep>) -> Self {
        Self {
            steps: Mutex::new(steps.into_iter().collect()),
            interrupt: Mutex::new(None),
            exited_after_stop: AtomicBool::new(false),
        }
    }

    fn next(&self, call: &str) -> ModelStep {
        lock(&self.steps)
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected model {call}"))
    }

    fn assert_complete(&self) {
        assert!(lock(&self.steps).is_empty(), "unused model operations");
    }
}

impl ModelAdapterPort for ScriptedModel {
    fn ready_model(&self) -> Result<Option<String>, ModelError> {
        let ModelStep::Ready(result) = self.next("ready_model") else {
            panic!("readiness query was out of sequence");
        };
        result
    }

    fn load_model(&self, model: &str) -> Result<(), ModelError> {
        let ModelStep::Load(expected, result) = self.next("load_model") else {
            panic!("load was out of sequence");
        };
        assert_eq!(model, expected);
        result
    }

    fn generate(
        &self,
        model: &str,
        actual: &Value,
        partial: bool,
        stop: &StopFlag,
    ) -> InferenceResult {
        match self.next("generate") {
            ModelStep::Generate(expected, expected_request, expected_partial, result) => {
                assert_eq!(model, expected);
                assert_eq!(actual, &expected_request);
                assert_eq!(partial, expected_partial);
                result
            }
            ModelStep::Suspend(expected, started, interrupted) => {
                assert_eq!(model, expected);
                assert_eq!(actual, &request(expected));
                assert!(partial);
                started.send(()).unwrap();
                interrupted
                    .recv_timeout(FIXTURE_TIMEOUT)
                    .expect("worker must interrupt inference");
                self.exited_after_stop
                    .store(stop.is_set(), Ordering::SeqCst);
                Err(ModelError::new(409, "fixture_interrupted"))
            }
            _ => panic!("generate was out of sequence"),
        }
    }

    fn interrupt(&self) {
        if let Some(signal) = lock(&self.interrupt).take() {
            signal.send(()).unwrap();
        }
    }
}

fn models() -> Vec<&'static str> {
    vec![MAIL_MODEL, FIRST_MODEL, NEXT_MODEL]
}

#[test]
fn worker_switches_model_after_cooldown_and_retries_an_identical_ambiguous_publication() {
    let shutdown = StopFlag::new();
    let stop = shutdown.clone();
    let now = Arc::new(AtomicU64::new(0));
    let advance = now.clone();
    let store = ScriptedStore::new([
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(FIRST_MODEL, false, Ok(())),
        StoreStep::Next(vec![MAIL_MODEL, FIRST_MODEL], None),
        StoreStep::Wait(Box::new(move || {
            advance.store(MODEL_RETRY_SECONDS as u64, Ordering::SeqCst)
        })),
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(NEXT_MODEL, true, Ok(())),
        StoreStep::Claim(NEXT_MODEL, Some(Box::new(job(NEXT_MODEL)))),
        StoreStep::Publish(
            published_answer(),
            Err(WorkerError::store(500, "sql_error", "[08006] disconnected")),
        ),
        StoreStep::Publish(published_answer(), Ok(())),
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(NEXT_MODEL, true, Ok(())),
        StoreStep::Claim(NEXT_MODEL, None),
        StoreStep::Wait(Box::new(move || stop.set())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([
        ModelStep::Ready(Ok(Some(FIRST_MODEL.into()))),
        ModelStep::Load(NEXT_MODEL, Err(ModelError::new(502, "forge_unavailable"))),
        ModelStep::Ready(Ok(None)),
        ModelStep::Ready(Ok(Some("unsupported-model".into()))),
        ModelStep::Load(NEXT_MODEL, Ok(())),
        ModelStep::Generate(NEXT_MODEL, request(NEXT_MODEL), true, Ok(answer())),
        ModelStep::Ready(Ok(Some(NEXT_MODEL.into()))),
    ]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
    worker.clock = Arc::new(move || now.load(Ordering::SeqCst) as f64);

    worker.run_forever(&shutdown);

    assert!(shutdown.is_set());
    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_withdraws_advertisement_when_runtime_readiness_is_lost() {
    let shutdown = StopFlag::new();
    let stop = shutdown.clone();
    let store = ScriptedStore::new([
        StoreStep::Next(models(), None),
        StoreStep::Advertise(FIRST_MODEL, true, Ok(())),
        StoreStep::Wait(Box::new(|| {})),
        StoreStep::Advertise(FIRST_MODEL, false, Ok(())),
        StoreStep::Next(models(), None),
        StoreStep::Wait(Box::new(move || stop.set())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([
        ModelStep::Ready(Ok(Some(FIRST_MODEL.into()))),
        ModelStep::Ready(Err(ModelError::new(502, "forge_unavailable"))),
    ]));

    ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone()).run_forever(&shutdown);

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_publishes_model_error_under_the_claimed_attempt_and_does_not_retry_a_conflict() {
    let failure = WorkerError::outcome_conflict();
    let store = ScriptedStore::new([StoreStep::Publish(
        json!({"error": "output_budget_exhausted"}),
        Err(failure.clone()),
    )]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Generate(
        FIRST_MODEL,
        request(FIRST_MODEL),
        true,
        Err(ModelError::new(422, "output_budget_exhausted")),
    )]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(failure)
    );

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_stops_ambiguous_publication_after_one_retry() {
    let disconnected = WorkerError::store(503, "unavailable", "proxy disconnected");
    let store = ScriptedStore::new([
        StoreStep::Publish(published_answer(), Err(disconnected.clone())),
        StoreStep::Publish(published_answer(), Err(disconnected.clone())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Generate(
        FIRST_MODEL,
        request(FIRST_MODEL),
        true,
        Ok(answer()),
    )]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(disconnected)
    );

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_interrupts_and_joins_inference_on_lost_lease_or_renewal_failure() {
    let store_error = WorkerError::access_denied();
    for (renewal, expected) in [
        (Ok(false), Ok(())),
        (Err(store_error.clone()), Err(store_error.clone())),
    ] {
        let (start, started) = mpsc::channel();
        let (interrupt, interrupted) = mpsc::channel();
        let store = ScriptedStore::new([StoreStep::Renew(Some(started), renewal)]);
        let adapter = Arc::new(ScriptedModel::new([ModelStep::Suspend(
            FIRST_MODEL,
            start,
            interrupted,
        )]));
        *lock(&adapter.interrupt) = Some(interrupt);
        let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
        worker.renew_interval = Duration::ZERO;

        assert_eq!(worker.process(job(FIRST_MODEL), &StopFlag::new()), expected);

        store.assert_complete();
        adapter.assert_complete();
        assert!(adapter.exited_after_stop.load(Ordering::SeqCst));
    }
}

#[test]
fn worker_refreshes_readiness_on_renewal_then_stops_if_advertisement_fails() {
    let (start, started) = mpsc::channel();
    let (interrupt, interrupted) = mpsc::channel();
    let failure = WorkerError::store(503, "unavailable", "readiness store unavailable");
    let store = ScriptedStore::new([
        StoreStep::Renew(Some(started), Ok(true)),
        StoreStep::Advertise(FIRST_MODEL, true, Err(failure.clone())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Suspend(
        FIRST_MODEL,
        start,
        interrupted,
    )]));
    *lock(&adapter.interrupt) = Some(interrupt);
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
    worker.renew_interval = Duration::ZERO;

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(failure)
    );

    store.assert_complete();
    adapter.assert_complete();
    assert!(adapter.exited_after_stop.load(Ordering::SeqCst));
}

struct Request {
    line: &'static str,
    body: Option<Value>,
    response: Vec<u8>,
}

impl Request {
    fn runtime(model: &str) -> Self {
        Self::get(wire(200, &json!({"state": "ready", "model": model})))
    }

    fn get(response: Vec<u8>) -> Self {
        Self {
            line: "GET /v1/runtime HTTP/1.1",
            body: None,
            response,
        }
    }

    fn completion(model: &str, response: Vec<u8>) -> Self {
        Self {
            line: "POST /v1/chat/completions HTTP/1.1",
            body: Some(request(model)),
            response,
        }
    }
}

fn wire(status: u16, body: &Value) -> Vec<u8> {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn reply(model: &str, finish_reason: &str, content: &str) -> Value {
    json!({
        "model": model,
        "choices": [{"finish_reason": finish_reason, "message": {"role": "assistant", "content": content}}],
        "usage": {"total_tokens": 11},
    })
}

fn chunked(body: &Value) -> Vec<u8> {
    let text = body.to_string();
    let (first, second) = text.split_at(text.len() / 2);
    format!(
        "HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n{:x};fixture\r\n{first}\r\n{:x}\r\n{second}\r\n0\r\n\r\n",
        first.len(), second.len()
    ).into_bytes()
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + FIXTURE_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_read_timeout(Some(FIXTURE_TIMEOUT)).unwrap();
                socket.set_write_timeout(Some(FIXTURE_TIMEOUT)).unwrap();
                return socket;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "scripted HTTP request did not arrive"
                );
                thread::park_timeout(Duration::from_millis(1));
            }
            Err(error) => panic!("fixture accept failed: {error}"),
        }
    }
}

fn listener() -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn check_request(socket: &TcpStream, line: &str, expected_body: Option<&Value>, port: u16) {
    socket.set_nonblocking(false).unwrap();
    let mut reader = BufReader::new(socket);
    let mut actual = String::new();
    reader.read_line(&mut actual).unwrap();
    assert_eq!(actual.trim_end(), line);
    let mut headers = BTreeMap::new();
    loop {
        actual.clear();
        let count = reader.read_line(&mut actual).unwrap();
        assert!(count > 0, "request ended in its headers");
        if actual == "\r\n" {
            break;
        }
        let (name, value) = actual.split_once(':').unwrap();
        assert!(headers
            .insert(name.to_ascii_lowercase(), value.trim().to_string())
            .is_none());
    }
    assert_eq!(headers["host"], format!("127.0.0.1:{port}"));
    assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["connection"], "close");
    if let Some(body) = expected_body {
        let len = headers["content-length"].parse::<usize>().unwrap();
        let mut data = vec![0; len];
        reader.read_exact(&mut data).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&data).unwrap(), *body);
    } else {
        assert!(!headers.contains_key("content-length"));
    }
}

fn http(script: impl IntoIterator<Item = Request>) -> (HttpModelAdapter, JoinHandle<()>) {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let script = script.into_iter().collect::<Vec<_>>();
    let server = thread::spawn(move || {
        for step in script {
            let mut socket = accept(&listener);
            check_request(&socket, step.line, step.body.as_ref(), port);
            socket.write_all(&step.response).unwrap();
        }
    });
    (HttpModelAdapter::new(TOKEN.into(), port), server)
}

#[test]
fn http_model_load_and_chunked_completion_are_bound_to_the_selected_model() {
    let (adapter, server) = http([
        Request::get(wire(
            200,
            &json!({"state": "loading", "model": FIRST_MODEL}),
        )),
        Request {
            line: "PUT /v1/runtime HTTP/1.1",
            body: Some(json!({"model": NEXT_MODEL})),
            response: wire(200, &json!({"state": "ready", "model": NEXT_MODEL})),
        },
        Request::runtime(NEXT_MODEL),
        Request::completion(
            NEXT_MODEL,
            chunked(&reply(NEXT_MODEL, "stop", "completed from chunks")),
        ),
    ]);

    assert_eq!(adapter.ready_model(), Ok(None));
    adapter.load_model(NEXT_MODEL).unwrap();
    assert_eq!(
        adapter.generate(NEXT_MODEL, &request(NEXT_MODEL), false, &StopFlag::new()),
        Ok((
            "completed from chunks".to_string(),
            json!({"total_tokens": 11}),
            "stop".into()
        ))
    );
    server.join().unwrap();
}

#[test]
fn http_refuses_wrong_runtime_before_submitting_generation() {
    let (adapter, server) = http([
        Request {
            line: "PUT /v1/runtime HTTP/1.1",
            body: Some(json!({"model": NEXT_MODEL})),
            response: wire(200, &json!({"state": "ready", "model": FIRST_MODEL})),
        },
        Request::runtime(FIRST_MODEL),
    ]);
    assert_eq!(
        adapter.load_model(NEXT_MODEL),
        Err(ModelError::new(502, "invalid_forge_runtime"))
    );
    assert_eq!(
        adapter.generate(NEXT_MODEL, &request(NEXT_MODEL), false, &StopFlag::new()),
        Err(ModelError::new(409, "model_not_ready"))
    );
    server.join().unwrap();
}

#[test]
fn http_requires_usable_content_and_explicit_permission_for_partial_output() {
    let mut partial = reply(FIRST_MODEL, "length", "bounded answer");
    partial["usage"] = json!([123]);
    let (adapter, server) = http([
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &partial)),
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &partial)),
        Request::runtime(FIRST_MODEL),
        Request::completion(FIRST_MODEL, wire(200, &reply(FIRST_MODEL, "length", "   "))),
    ]);
    let stop = StopFlag::new();
    let request = request(FIRST_MODEL);

    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, false, &stop),
        Err(ModelError::new(422, "output_budget_exhausted"))
    );
    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, true, &stop),
        Ok(("bounded answer".into(), json!({}), "length".into()))
    );
    assert_eq!(
        adapter.generate(FIRST_MODEL, &request, true, &stop),
        Err(ModelError::new(422, "output_budget_exhausted"))
    );
    server.join().unwrap();
}

#[test]
fn http_rejects_untrusted_completion_documents() {
    let mut wrong_role = reply(FIRST_MODEL, "stop", "wrong sender");
    wrong_role["choices"][0]["message"]["role"] = json!("user");
    let mut missing_message = reply(FIRST_MODEL, "stop", "missing");
    missing_message["choices"][0]
        .as_object_mut()
        .unwrap()
        .remove("message");
    for body in [
        json!({"choices": []}),
        missing_message,
        wrong_role,
        reply(NEXT_MODEL, "stop", "wrong model"),
        reply(FIRST_MODEL, "filtered", "wrong termination"),
        reply(FIRST_MODEL, "stop", "unexpected\0control"),
        reply(FIRST_MODEL, "stop", &"a".repeat(65_537)),
    ] {
        let (adapter, server) = http([
            Request::runtime(FIRST_MODEL),
            Request::completion(FIRST_MODEL, wire(200, &body)),
        ]);
        assert_eq!(
            adapter.generate(FIRST_MODEL, &request(FIRST_MODEL), true, &StopFlag::new()),
            Err(ModelError::new(502, "invalid_forge_reply"))
        );
        server.join().unwrap();
    }
}

#[test]
fn http_maps_busy_timeout_mail_and_unavailable_statuses() {
    let mut mail = request(MAIL_MODEL);
    mail["mail_profile"] = json!({"key": "fixture"});
    let (adapter, server) = http([
        Request::get(wire(409, &json!({}))),
        Request::get(wire(504, &json!({}))),
        Request::get(wire(418, &json!({}))),
        Request::runtime(MAIL_MODEL),
        Request {
            line: "POST /v1/chat/completions HTTP/1.1",
            body: Some(mail.clone()),
            response: wire(422, &json!({})),
        },
    ]);
    for code in ["forge_busy", "forge_timeout", "forge_unavailable"] {
        assert_eq!(adapter.ready_model(), Err(ModelError::new(502, code)));
    }
    assert_eq!(
        adapter.generate(MAIL_MODEL, &mail, false, &StopFlag::new()),
        Err(ModelError::new(422, "mail_profile_mismatch"))
    );
    server.join().unwrap();
}

#[test]
fn http_rejects_malformed_response_framing_and_bounded_sizes() {
    let fixtures = [
        (b"not an HTTP status\r\n\r\n".to_vec(), "forge_unavailable"),
        (
            b"HTTP/1.1 200 Mock\r\n\r\nnot JSON".to_vec(),
            "invalid_forge_reply",
        ),
        (
            format!(
                "HTTP/1.1 200 Mock\r\nContent-Length: {}\r\n\r\n",
                MAX_BODY + 1
            )
            .into_bytes(),
            "forge_response_too_large",
        ),
        (
            format!(
                "HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                MAX_BODY + 1
            )
            .into_bytes(),
            "forge_response_too_large",
        ),
        (
            b"HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\nx\r\n".to_vec(),
            "forge_unavailable",
        ),
        (
            b"HTTP/1.1 200 Mock\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n}no".to_vec(),
            "invalid_forge_reply",
        ),
    ];
    for (response, code) in fixtures {
        let (adapter, server) = http([Request::get(response)]);
        assert_eq!(adapter.ready_model(), Err(ModelError::new(502, code)));
        server.join().unwrap();
    }
}

#[test]
fn http_does_not_write_a_request_if_the_attempt_is_already_stopped() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let mut socket = accept(&listener);
        let _ = socket.set_nonblocking(false);
        let mut byte = [0];
        assert_eq!(socket.read(&mut byte).unwrap(), 0);
    });
    let stop = StopFlag::new();
    stop.set();

    assert_eq!(
        HttpModelAdapter::new(TOKEN.into(), port).generate(
            FIRST_MODEL,
            &request(FIRST_MODEL),
            false,
            &stop
        ),
        Err(ModelError::new(409, "lease_lost"))
    );
    server.join().unwrap();
}

#[test]
fn http_interrupt_shuts_down_the_current_inference_exchange() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let (observed, pending) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut runtime = accept(&listener);
        check_request(&runtime, "GET /v1/runtime HTTP/1.1", None, port);
        runtime
            .write_all(&wire(200, &json!({"state": "ready", "model": FIRST_MODEL})))
            .unwrap();
        drop(runtime);

        let mut generation = accept(&listener);
        check_request(
            &generation,
            "POST /v1/chat/completions HTTP/1.1",
            Some(&request(FIRST_MODEL)),
            port,
        );
        observed.send(()).unwrap();
        let mut byte = [0];
        assert_eq!(generation.read(&mut byte).unwrap(), 0);
    });
    let adapter = Arc::new(HttpModelAdapter::new(TOKEN.into(), port));
    let inference = adapter.clone();
    let handle = thread::spawn(move || {
        inference.generate(FIRST_MODEL, &request(FIRST_MODEL), false, &StopFlag::new())
    });

    pending
        .recv_timeout(FIXTURE_TIMEOUT)
        .expect("completion request was not observed");
    adapter.interrupt();

    assert_eq!(
        handle.join().unwrap(),
        Err(ModelError::new(502, "forge_unavailable"))
    );
    server.join().unwrap();
}

fn expect_client_closed(socket: &mut TcpStream) {
    let mut byte = [0];
    match socket.read(&mut byte) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        outcome => panic!("completed exchange still holds its client socket: {outcome:?}"),
    }
}

#[test]
fn http_completed_exchange_releases_its_socket_while_the_adapter_is_live() {
    for (response, expected) in [
        (
            chunked(&json!({"state": "ready", "model": FIRST_MODEL})),
            Ok(Some(FIRST_MODEL.to_string())),
        ),
        (
            b"HTTP/1.1 409 Mock\r\nContent-Length: 0\r\n\r\n".to_vec(),
            Err(ModelError::new(502, "forge_busy")),
        ),
    ] {
        let listener = listener();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            check_request(&socket, "GET /v1/runtime HTTP/1.1", None, port);
            socket.write_all(&response).unwrap();
            expect_client_closed(&mut socket);
        });
        let adapter = HttpModelAdapter::new(TOKEN.into(), port);

        assert_eq!(adapter.ready_model(), expected);
        server.join().unwrap();
        // Keep the adapter alive through the close check.
        drop(adapter);
    }
}

#[test]
fn http_older_completion_keeps_the_newer_exchange_interruptible() {
    let listener = listener();
    let port = listener.local_addr().unwrap().port();
    let (received, waiting) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut older = accept(&listener);
        check_request(&older, "GET /v1/runtime HTTP/1.1", None, port);
        received.send(()).unwrap();

        let mut newer = accept(&listener);
        check_request(&newer, "GET /v1/runtime HTTP/1.1", None, port);
        older
            .write_all(&chunked(&json!({"state": "ready", "model": FIRST_MODEL})))
            .unwrap();
        expect_client_closed(&mut older);
        expect_client_closed(&mut newer);
    });
    let adapter = Arc::new(HttpModelAdapter::new(TOKEN.into(), port));
    let older_adapter = adapter.clone();
    let older = thread::spawn(move || older_adapter.ready_model());
    waiting
        .recv_timeout(FIXTURE_TIMEOUT)
        .expect("older request was not observed");
    let newer_adapter = adapter.clone();
    let newer = thread::spawn(move || newer_adapter.ready_model());

    assert_eq!(older.join().unwrap(), Ok(Some(FIRST_MODEL.to_string())));
    adapter.interrupt();

    assert_eq!(
        newer.join().unwrap(),
        Err(ModelError::new(502, "forge_unavailable"))
    );
    server.join().unwrap();
}
