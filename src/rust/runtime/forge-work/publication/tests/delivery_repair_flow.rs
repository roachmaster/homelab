//! Exercise the public repair consumer with private in-memory admission boundaries.
use forge_work::flow_config::{ExternalWorkflowPolicy, EXTERNAL_AUTONOMY_VERSION};
use forge_work::publication::delivery_repair::{
    DeliveryRepairConfig, DeliveryRepairConsumer, DeliveryRepairConsumerFactory,
    DeliveryRepairStorePort, RepairSnapshotsPort, RepairSubmit, RepairSubmitPort,
};
use forge_work::workflow_policy::ProjectWorkflowPolicy;
use forge_work::WorkError;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

const OPERATION: &str = "79000000-0000-4000-8000-000000000001";
const LEASE: &str = "79000000-0000-4000-8000-000000000002";
const VERIFICATION: &str = "79000000-0000-4000-8000-000000000003";
const ACTION: &str = "79000000-0000-4000-8000-000000000004";
const TASK: &str = "79000000-0000-4000-8000-000000000005";
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const POLICY: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const AUTHOR: &str = "codex-primary";
const REVIEWER: &str = "agy-primary";
const EXTERNAL_AUTHOR: &str = "dot-primary";

fn config() -> DeliveryRepairConfig {
    DeliveryRepairConfig {
        delivery_enabled: true,
        delivery_repair_projects: HashSet::from(["homelab".to_string()]),
        project_workflows: vec![(
            "homelab".to_string(),
            ProjectWorkflowPolicy::new(AUTHOR, REVIEWER, 2, true).unwrap(),
        )],
        external_workflows: vec![(
            "homelab".to_string(),
            ExternalWorkflowPolicy::new(
                EXTERNAL_AUTHOR,
                REVIEWER,
                2,
                2,
                true,
                "merge",
                EXTERNAL_AUTONOMY_VERSION,
            )
            .unwrap(),
        )],
        profiles: vec![
            (AUTHOR.to_string(), true),
            (REVIEWER.to_string(), true),
            (EXTERNAL_AUTHOR.to_string(), true),
        ],
        repair_policy: json!({"max_main_repairs": 2}),
    }
}

fn job() -> Value {
    json!({
        "operation_id": OPERATION, "lease_token": LEASE, "generation": 4,
        "project_alias":"homelab", "base_revision":BASE,
        "verification_id":VERIFICATION, "merge_commit":MAIN, "merge_tree":TREE,
        "verification_receipt":{"action_id":ACTION,"build_number":27,"failure":"test_command_failed"},
        "original":{"prompt":"Preserve the existing release workflow.","acceptance_criteria":"Release remains safe."},
        "request":null,
    })
}

fn admitted() -> Value {
    json!({"task_id":TASK,"status":"queued"})
}

#[derive(Debug, PartialEq)]
enum Event {
    Claim,
    Snapshot(String),
    Checkpoint,
    Renew,
    Submit,
    Finish(String),
}

struct State {
    queue: VecDeque<Value>,
    active: Option<Value>,
    intent: Option<Value>,
    submit: VecDeque<Result<Value, WorkError>>,
    submitted: Vec<RepairSubmit>,
    finishes: Vec<(String, Value, String)>,
    events: Vec<Event>,
    checkpoint_allowed: bool,
    renew_allowed: bool,
    acknowledge_finish: bool,
}

impl State {
    fn new(job: Value) -> Self {
        Self {
            queue: VecDeque::from([job]),
            active: None,
            intent: None,
            submit: VecDeque::new(),
            submitted: Vec::new(),
            finishes: Vec::new(),
            events: Vec::new(),
            checkpoint_allowed: true,
            renew_allowed: true,
            acknowledge_finish: true,
        }
    }
}

#[derive(Clone)]
struct Port(Arc<Mutex<State>>);

impl RepairSnapshotsPort for Port {
    fn native_snapshot(
        &mut self,
        policy: &ProjectWorkflowPolicy,
        repair_policy: &Value,
    ) -> Result<Value, WorkError> {
        assert_eq!(policy.author_profile, AUTHOR);
        assert_eq!(policy.reviewer_profile, REVIEWER);
        assert_eq!(repair_policy, &json!({"max_main_repairs":2}));
        self.0
            .lock()
            .unwrap()
            .events
            .push(Event::Snapshot("native".to_string()));
        Ok(json!({"policy_digest":POLICY}))
    }

    fn external_snapshot(&mut self, policy: &ExternalWorkflowPolicy) -> Result<Value, WorkError> {
        assert_eq!(policy.author_profile, EXTERNAL_AUTHOR);
        assert_eq!(policy.reviewer_profile, REVIEWER);
        self.0
            .lock()
            .unwrap()
            .events
            .push(Event::Snapshot("external".to_string()));
        Ok(json!({"policy_digest":POLICY}))
    }
}

impl DeliveryRepairStorePort for Port {
    fn claim(&mut self, worker_id: &str) -> Result<Option<Value>, WorkError> {
        assert_eq!(worker_id, "delivery-repair");
        let mut state = self.0.lock().unwrap();
        assert!(state.active.is_none());
        state.events.push(Event::Claim);
        let next = state.queue.pop_front();
        state.active = next.clone();
        Ok(next)
    }

    fn renew(&mut self, job: &Value) -> Result<bool, WorkError> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.active.as_ref(), Some(job));
        state.events.push(Event::Renew);
        let allowed = state.renew_allowed;
        if !allowed {
            state.active = None;
        }
        Ok(allowed)
    }

    fn checkpoint(&mut self, job: &Value, intent: &Value) -> Result<bool, WorkError> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.active.as_ref(), Some(job));
        state.events.push(Event::Checkpoint);
        if !state.checkpoint_allowed {
            state.active = None;
            return Ok(false);
        }
        if let Some(frozen) = &state.intent {
            assert_eq!(frozen, intent);
        } else {
            state.intent = Some(intent.clone());
        }
        Ok(true)
    }

    fn finish(
        &mut self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, WorkError> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.active.as_ref(), Some(job));
        state.events.push(Event::Finish(status.to_string()));
        state.active = None;
        if !state.acknowledge_finish {
            return Ok(false);
        }
        state
            .finishes
            .push((status.to_string(), receipt.clone(), summary.to_string()));
        Ok(true)
    }
}

impl RepairSubmitPort for Port {
    fn submit(&mut self, submit: &RepairSubmit) -> Result<Value, WorkError> {
        let mut state = self.0.lock().unwrap();
        let active = state
            .active
            .as_ref()
            .expect("normal admission requires claim");
        let frozen = state
            .intent
            .as_ref()
            .expect("normal admission requires checkpoint");
        assert!(state.renew_allowed);
        let command = &frozen["command"];
        assert_eq!(submit.project_alias, command["project_alias"]);
        assert_eq!(submit.base_revision, command["base_revision"]);
        assert_eq!(submit.prompt, command["prompt"]);
        assert_eq!(submit.acceptance_criteria, command["acceptance_criteria"]);
        assert_eq!(submit.idempotency_key, command["idempotency_key"]);
        assert_eq!(
            submit.delivery_admission,
            Some(json!({
                "operation_id":active["operation_id"],"generation":active["generation"],"lease_token":active["lease_token"],
            }))
        );
        state.events.push(Event::Submit);
        state.submitted.push(submit.clone());
        state
            .submit
            .pop_front()
            .expect("unexpected normal admission request")
    }
}

fn factory(
    config: DeliveryRepairConfig,
    state: &Arc<Mutex<State>>,
) -> DeliveryRepairConsumerFactory {
    DeliveryRepairConsumerFactory {
        config,
        snapshots: Box::new(Port(state.clone())),
        store: Box::new(Port(state.clone())),
        submit: Box::new(Port(state.clone())),
    }
}

fn setup(config: DeliveryRepairConfig, job: Value) -> (DeliveryRepairConsumer, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State::new(job)));
    let consumer = factory(config, &state).create().unwrap().unwrap();
    (consumer, state)
}

#[test]
fn normal_admission_follows_frozen_native_or_external_policy() {
    for (mode, author) in [("native", AUTHOR), ("external", EXTERNAL_AUTHOR)] {
        let mut config = config();
        if mode == "external" {
            config.project_workflows.clear();
        }
        let (mut consumer, state) = setup(config, job());
        state.lock().unwrap().submit.push_back(Ok(admitted()));
        assert!(consumer.run_once().unwrap());
        assert!(!consumer.run_once().unwrap());

        let state = state.lock().unwrap();
        assert_eq!(
            state.events,
            [
                Event::Claim,
                Event::Snapshot(mode.to_string()),
                Event::Checkpoint,
                Event::Renew,
                Event::Submit,
                Event::Finish("admitted".to_string()),
                Event::Claim,
            ]
        );
        let submitted = &state.submitted[0];
        assert_eq!(submitted.agent_profile, author);
        assert_eq!(submitted.mode, "plan");
        assert!(!submitted.auto_repair);
        assert_eq!(submitted.workflow_policy_digest.as_deref(), Some(POLICY));
        assert_eq!(submitted.workflow_policy_id, None);
        assert_eq!(submitted.base_revision, BASE);
        assert_eq!(
            submitted.idempotency_key,
            format!("delivery-repair.{OPERATION}")
        );
        assert!(submitted.prompt.contains(MAIN));
        assert!(submitted.prompt.contains(ACTION));
        assert!(submitted.prompt.contains("\"build_number\":27"));
        assert!(submitted
            .prompt
            .contains("Preserve the existing release workflow."));
        assert!(submitted.prompt.contains("Release remains safe."));
        assert!(!submitted.prompt.contains(LEASE));
        let intent = state.intent.as_ref().unwrap();
        assert_eq!(intent["intent_digest"].as_str().unwrap().len(), 64);
        assert_eq!(state.finishes[0].1, admitted());
    }
}

#[test]
fn backpressure_reuses_the_frozen_admission_without_refreshing_policy_or_prompt() {
    let (mut consumer, state) = setup(config(), job());
    state
        .lock()
        .unwrap()
        .submit
        .extend([Err(WorkError::rejected(429, "queue_full")), Ok(admitted())]);
    assert!(consumer.run_once().unwrap());

    let mut replay = job();
    {
        let store = state.lock().unwrap();
        assert_eq!(store.finishes[0].0, "pending");
        assert_eq!(store.finishes[0].1, json!({"reason":"queue_full"}));
        replay["request"] = store.intent.clone().unwrap();
    }
    replay["original"]["prompt"] = json!("unrelated new producer text");
    state.lock().unwrap().queue.push_back(replay);
    assert!(consumer.run_once().unwrap());

    let store = state.lock().unwrap();
    assert_eq!(store.submitted.len(), 2);
    assert_eq!(store.submitted[0], store.submitted[1]);
    assert_eq!(
        store
            .events
            .iter()
            .filter(|event| matches!(event, Event::Snapshot(_)))
            .count(),
        1
    );
    assert_eq!(store.finishes[1].0, "admitted");
}

#[test]
fn lost_checkpoint_or_lease_never_calls_normal_admission() {
    for checkpoint_allowed in [false, true] {
        let (mut consumer, state) = setup(config(), job());
        {
            let mut state = state.lock().unwrap();
            state.checkpoint_allowed = checkpoint_allowed;
            state.renew_allowed = false;
        }
        assert!(consumer.run_once().unwrap());
        let state = state.lock().unwrap();
        assert!(state.submitted.is_empty());
        assert!(state.finishes.is_empty());
        assert_eq!(state.events.contains(&Event::Renew), checkpoint_allowed);
        assert_eq!(state.intent.is_some(), checkpoint_allowed);
    }
}

#[test]
fn an_existing_receipt_after_lost_finish_is_reused_without_duplicate_admission() {
    let (mut consumer, state) = setup(config(), job());
    {
        let mut state = state.lock().unwrap();
        state.acknowledge_finish = false;
        state.submit.push_back(Ok(admitted()));
    }
    assert!(consumer.run_once().unwrap());
    let mut replay = job();
    replay["existing_receipt"] = admitted();
    {
        let mut state = state.lock().unwrap();
        assert_eq!(state.submitted.len(), 1);
        assert!(state.finishes.is_empty());
        state.acknowledge_finish = true;
        state.queue.push_back(replay);
    }
    assert!(consumer.run_once().unwrap());

    let state = state.lock().unwrap();
    assert_eq!(state.submitted.len(), 1);
    assert_eq!(state.finishes.len(), 1);
    assert_eq!(state.finishes[0].0, "admitted");
    assert_eq!(state.finishes[0].1, admitted());
    assert!(state.finishes[0].2.contains("without duplicate model work"));
}

#[test]
fn policy_and_manifest_failures_do_not_create_code_repairs() {
    for reason in ["gate_manifest_mismatch", "denied", "policy_stale"] {
        let mut job = job();
        let mut configuration = config();
        if reason == "gate_manifest_mismatch" {
            job["verification_receipt"]["failure"] = json!(reason);
        } else if reason == "denied" {
            configuration.profiles[1].1 = false;
        }
        let (mut consumer, state) = setup(configuration, job);
        if reason == "policy_stale" {
            state
                .lock()
                .unwrap()
                .submit
                .push_back(Err(WorkError::rejected(409, reason)));
        }
        assert!(consumer.run_once().unwrap());
        let state = state.lock().unwrap();
        assert_eq!(state.finishes[0].0, "needs_attention");
        assert_eq!(state.finishes[0].1, json!({"reason":reason}));
        assert_eq!(state.submitted.len(), usize::from(reason == "policy_stale"));
        if reason == "gate_manifest_mismatch" {
            assert!(!state
                .events
                .iter()
                .any(|event| matches!(event, Event::Snapshot(_))));
        }
    }
}

#[test]
fn factory_requires_explicit_project_selection_and_enabled_delivery() {
    let state = Arc::new(Mutex::new(State::new(job())));
    let mut empty = config();
    empty.delivery_repair_projects.clear();
    assert!(factory(empty, &state).create().unwrap().is_none());
    let mut disabled = config();
    disabled.delivery_enabled = false;
    assert!(factory(disabled, &state).create().is_err());
    assert!(state.lock().unwrap().events.is_empty());
}
