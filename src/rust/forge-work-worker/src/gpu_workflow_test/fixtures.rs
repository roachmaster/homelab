use super::super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

pub(super) const FIRST_MODEL: &str = "gpt-oss-20b";
pub(super) const NEXT_MODEL: &str = "qwen2.5-coder-7b";
const RUN: &str = "fixture-run";
const ATTEMPT: &str = "fixture-attempt";
pub(super) const TOKEN: &str = "local-fixture-token";
pub(super) const FIXTURE_TIMEOUT: Duration = Duration::from_secs(3);
type InferenceResult = Result<(String, Value, String), ModelError>;

pub(super) fn job(model: &str) -> GpuJob {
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

pub(super) fn request(model: &str) -> Value {
    json!({
        "model": model, "messages": job(model).messages,
        "max_tokens": 32, "temperature": 0.25, "stream": false,
    })
}

pub(super) fn answer() -> (String, Value, String) {
    (
        "fixture answer".into(),
        json!({"prompt_tokens": 8, "completion_tokens": 3, "total_tokens": 11, "internal": 99}),
        "stop".into(),
    )
}

pub(super) fn published_answer() -> Value {
    json!({
        "answer": "fixture answer", "usage": {"prompt_tokens": 8, "completion_tokens": 3, "total_tokens": 11},
        "finish_reason": "stop",
    })
}

pub(super) enum StoreStep {
    Advertise(&'static str, bool, Result<(), WorkerError>),
    Next(Vec<&'static str>, Option<&'static str>),
    Claim(&'static str, Option<Box<GpuJob>>),
    Renew(Option<Receiver<()>>, Result<bool, WorkerError>),
    Publish(Value, Result<(), WorkerError>),
    Wait(Box<dyn FnOnce() + Send>),
}

#[derive(Clone)]
pub(super) struct ScriptedStore(Arc<Mutex<VecDeque<StoreStep>>>);

impl ScriptedStore {
    pub(super) fn new(steps: impl IntoIterator<Item = StoreStep>) -> Self {
        Self(Arc::new(Mutex::new(steps.into_iter().collect())))
    }

    fn next(&self, call: &str) -> StoreStep {
        lock(&self.0)
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected store {call}"))
    }

    pub(super) fn assert_complete(&self) {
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

pub(super) enum ModelStep {
    Ready(Result<Option<String>, ModelError>),
    Load(&'static str, Result<(), ModelError>),
    Generate(&'static str, Value, bool, InferenceResult),
    Suspend(&'static str, Sender<()>, Receiver<()>),
}

pub(super) struct ScriptedModel {
    steps: Mutex<VecDeque<ModelStep>>,
    pub(super) interrupt: Mutex<Option<Sender<()>>>,
    pub(super) exited_after_stop: AtomicBool,
}

impl ScriptedModel {
    pub(super) fn new(steps: impl IntoIterator<Item = ModelStep>) -> Self {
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

    pub(super) fn assert_complete(&self) {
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

pub(super) fn models() -> Vec<&'static str> {
    vec![MAIL_MODEL, FIRST_MODEL, NEXT_MODEL]
}
