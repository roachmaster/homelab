use super::*;
use crate::publication::delivery_ops::{ActorPort, ReleaseProvider, POLICY};

struct ActorStep {
    operation: &'static str,
    plan: Option<Value>,
    response: Result<Value, String>,
    requires_checkpoint: bool,
    drop_lease: bool,
}

impl ActorStep {
    fn response(operation: &'static str, plan: Option<&Value>, response: Value) -> Self {
        Self {
            operation,
            plan: plan.cloned(),
            response: Ok(response),
            requires_checkpoint: matches!(operation, "activate" | "rollback"),
            drop_lease: false,
        }
    }
}

struct Actor {
    steps: Arc<Mutex<VecDeque<ActorStep>>>,
    store: Arc<Mutex<State>>,
    observations: Arc<Mutex<Vec<String>>>,
}

impl ActorPort for Actor {
    fn validate(&self) -> Result<(), String> {
        panic!("fixture actor is already selected at composition")
    }

    fn call(
        &mut self,
        action: &str,
        release_id: &str,
        identity: &Value,
        plan: Option<&Value>,
        authority: &Value,
    ) -> Result<Value, String> {
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected portal actor action {action}"));
        assert_eq!(step.operation, action);
        assert_eq!(step.plan.as_ref(), plan);
        let mut store = self.store.lock().unwrap();
        let job = store.active.as_ref().expect("actor call requires a claim");
        assert_eq!(job["release_id"], release_id);
        assert_eq!(identity.as_object().unwrap().len(), IDENTITY.len());
        for key in IDENTITY {
            assert_eq!(identity[key], job[key]);
        }
        assert_eq!(
            authority,
            &json!({"generation":job["generation"],"lease_token":job["lease_token"]})
        );
        if step.requires_checkpoint {
            assert_eq!(
                store.checkpoints.last(),
                plan,
                "protected effect requires exact durable plan"
            );
        }
        if step.drop_lease {
            store.renew = false;
        }
        self.observations.lock().unwrap().push(action.to_string());
        step.response
    }
}

struct Fixture {
    worker: ReleaseWorker,
    store: Arc<Mutex<State>>,
    steps: Arc<Mutex<VecDeque<ActorStep>>>,
    observations: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn new(job: Value, script: impl IntoIterator<Item = ActorStep>) -> Self {
        let (mut worker, store) = worker(vec![job], Persistence::Ack);
        store.lock().unwrap().checkpoint_allowed = Some(true);
        let steps = Arc::new(Mutex::new(script.into_iter().collect()));
        let observations = Arc::new(Mutex::new(Vec::new()));
        worker.provider = Box::new(ReleaseProvider {
            config: worker.config.clone(),
            actor: Box::new(Actor {
                steps: steps.clone(),
                store: store.clone(),
                observations: observations.clone(),
            }),
        });
        Self {
            worker,
            store,
            steps,
            observations,
        }
    }

    fn complete(&self, operations: &[&str]) {
        assert!(self.steps.lock().unwrap().is_empty());
        assert_eq!(&*self.observations.lock().unwrap(), operations);
    }

    fn finished(&self, index: usize, status: &str) -> Value {
        let store = self.store.lock().unwrap();
        let finish = &store.finishes[index];
        assert_eq!(finish.1, status);
        finish.2.clone()
    }
}

fn fresh() -> (Value, Value) {
    let mut initial = job(true);
    let plan = initial["request"].take();
    (initial, plan)
}

fn planned(plan: &Value) -> Value {
    json!({"status":"planned","plan":plan})
}

fn proof(plan: &Value, status: &str, rolled_back: bool) -> Value {
    let mut receipt = plan.clone();
    receipt["unit"] = json!("homelab-web.service");
    receipt["health_confirmed"] = json!(true);
    receipt["entry_bridge_confirmed"] = json!(true);
    receipt["cleanup_confirmed"] = json!(true);
    receipt["rollback_confirmed"] = json!(rolled_back);
    receipt["activation_receipt_sha256"] = json!("9".repeat(64));
    json!({"status":status,"receipt":receipt,"summary":"Verified actor observation"})
}

fn retarget_artifact(plan: &Value) -> Value {
    let mut altered = plan.clone();
    altered.as_object_mut().unwrap().remove("plan_sha256");
    altered["artifact_manifest_sha256"] = json!("a".repeat(64));
    let encoded = crate::canonical::canonical_json(&altered);
    altered["plan_sha256"] = json!(crate::canonical::sha256_hex(encoded.as_bytes()));
    altered
}

#[test]
fn a_real_release_provider_checkpoints_exact_plan_before_activation() {
    let (job, plan) = fresh();
    let activation = proof(&plan, "deployed", false);
    let mut fixture = Fixture::new(
        job.clone(),
        [
            ActorStep::response("plan", None, planned(&plan)),
            ActorStep::response("activate", Some(&plan), activation.clone()),
        ],
    );
    assert!(fixture.worker.run_once().unwrap());
    assert!(!fixture.worker.run_once().unwrap());

    assert_eq!(fixture.finished(0, "deployed"), activation["receipt"]);
    let store = fixture.store.lock().unwrap();
    assert_eq!(store.checkpoints, [plan]);
    assert_eq!(store.claimed, [job["release_id"].as_str().unwrap()]);
    assert!(store.active.is_none());
    drop(store);
    fixture.complete(&["plan", "activate"]);
}

#[test]
fn revoked_admission_rolls_back_the_bound_plan_and_requires_health_proof() {
    for confirmed in [true, false] {
        let (job, plan) = fresh();
        let mut rollback = proof(&plan, "failed", true);
        rollback["receipt"]["entry_bridge_confirmed"] = json!(confirmed);
        let mut fixture = Fixture::new(
            job,
            [
                ActorStep::response("plan", None, planned(&plan)),
                ActorStep::response("rollback", Some(&plan), rollback.clone()),
            ],
        );
        fixture
            .store
            .lock()
            .unwrap()
            .start_admissions
            .extend([true, false]);
        assert!(fixture.worker.run_once().unwrap());

        if confirmed {
            assert_eq!(fixture.finished(0, "failed"), rollback["receipt"]);
        } else {
            let saved = fixture.finished(0, "pending");
            assert_eq!(saved["plan_sha256"], plan["plan_sha256"]);
            assert_eq!(saved["reconciliation_required"], true);
            assert!(saved.get("cleanup_confirmed").is_none());
        }
        fixture.complete(&["plan", "rollback"]);
    }
}

#[test]
fn uncertain_plan_response_recovers_the_original_actor_result_without_second_activation() {
    let (mut job, plan) = fresh();
    let terminal = proof(&plan, "deployed", false);
    let mut fixture = Fixture::new(
        job.clone(),
        [
            ActorStep {
                operation: "plan",
                plan: None,
                response: Err("release actor response unavailable".to_string()),
                requires_checkpoint: false,
                drop_lease: false,
            },
            ActorStep::response("reconcile", None, terminal.clone()),
        ],
    );
    assert!(fixture.worker.run_once().unwrap());
    let pending = fixture.finished(0, "pending");
    assert_eq!(pending["reconciliation_required"], true);
    assert!(pending.get("plan_sha256").is_none());
    assert!(fixture.store.lock().unwrap().checkpoints.is_empty());
    job["receipt"] = pending;
    fixture.store.lock().unwrap().queue.push_back(job);
    assert!(fixture.worker.run_once().unwrap());

    assert_eq!(fixture.finished(1, "deployed"), terminal["receipt"]);
    assert_eq!(fixture.store.lock().unwrap().checkpoints, [plan]);
    fixture.complete(&["plan", "reconcile"]);
}

#[test]
fn existing_plan_cannot_be_retargeted_or_finished_with_unbound_actor_proof() {
    for (field, replacement) in [
        ("ci_receipt_sha256", json!("f".repeat(64))),
        ("entry_bridge_confirmed", json!(false)),
        ("health_confirmed", json!(false)),
        ("cleanup_confirmed", json!(false)),
        ("activation_receipt_sha256", json!("malformed")),
        ("unit", json!("unapproved.service")),
    ] {
        let job = job(true);
        let plan = &job["request"];
        let mut forged = proof(plan, "deployed", false);
        forged["receipt"][field] = replacement;
        let mut fixture = Fixture::new(
            job.clone(),
            [ActorStep::response("reconcile", Some(plan), forged)],
        );
        assert!(fixture.worker.run_once().unwrap());
        let saved = fixture.finished(0, "pending");
        assert_eq!(saved["reconciliation_required"], true);
        assert_eq!(saved["plan_sha256"], plan["plan_sha256"]);
        assert!(fixture.store.lock().unwrap().checkpoints.is_empty());
        fixture.complete(&["reconcile"]);
    }

    let job = job(true);
    let plan = &job["request"];
    assert_eq!(plan["policy"], POLICY);
    let altered = retarget_artifact(plan);
    let mut fixture = Fixture::new(
        job.clone(),
        [ActorStep::response(
            "reconcile",
            Some(plan),
            planned(&altered),
        )],
    );
    assert!(fixture.worker.run_once().unwrap());
    assert_eq!(
        fixture.finished(0, "pending")["plan_sha256"],
        plan["plan_sha256"]
    );
    assert!(fixture.store.lock().unwrap().checkpoints.is_empty());
    fixture.complete(&["reconcile"]);
}

#[test]
fn stale_lease_or_rejected_checkpoint_never_activates_the_plan() {
    for lost in [false, true] {
        let (job, plan) = fresh();
        let mut prepare = ActorStep::response("plan", None, planned(&plan));
        prepare.drop_lease = lost;
        let mut fixture = Fixture::new(job, [prepare]);
        fixture.store.lock().unwrap().checkpoint_allowed = Some(false);
        let result = fixture.worker.run_once();
        if lost {
            let failure = result.unwrap_err();
            assert!(
                matches!(failure, ProviderError::Publication(ref error) if error.code() == "release_lease_lost")
            );
            assert!(fixture.store.lock().unwrap().finishes.is_empty());
        } else {
            assert!(result.unwrap());
            assert_eq!(
                fixture.finished(0, "pending")["reconciliation_required"],
                true
            );
            assert!(!fixture
                .finished(0, "pending")
                .as_object()
                .unwrap()
                .contains_key("plan_sha256"));
        }
        assert!(fixture.store.lock().unwrap().checkpoints.is_empty());
        fixture.complete(&["plan"]);
    }
}

#[test]
fn malformed_authority_or_plan_is_rejected_before_actor_invocation() {
    let (mut job, _plan) = fresh();
    job["generation"] = json!(0);
    let mut fixture = Fixture::new(job, []);
    assert!(fixture.worker.run_once().unwrap());
    assert_eq!(
        fixture.finished(0, "pending")["reconciliation_required"],
        true
    );
    fixture.complete(&[]);

    let mut old = super::job(true);
    old["request"]["plan_sha256"] = json!("0".repeat(64));
    let mut fixture = Fixture::new(old.clone(), []);
    assert!(fixture.worker.run_once().unwrap());
    assert_eq!(
        fixture.finished(0, "pending")["plan_sha256"],
        old["request"]["plan_sha256"]
    );
    assert!(fixture.store.lock().unwrap().checkpoints.is_empty());
    fixture.complete(&[]);
}
