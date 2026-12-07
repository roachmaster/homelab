use super::plan::{release_fixture, ReleaseFixture};
use crate::portal_release_actor::config::{
    canonical, decode, sha, ActorConfig, CORE, ENTRY_PORT, ROLLBACK_RESTART_LIMIT,
    STARTUP_IDENTITY_SECONDS, UNIT,
};
use crate::portal_release_actor::system::{Probe, SystemPort};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy)]
enum Override {
    Target,
    Previous,
}

struct Checkpoint {
    phase: &'static str,
    diagnostic: Option<&'static str>,
    override_kind: Override,
    rollback_attempts: i64,
}

impl Checkpoint {
    fn activation(diagnostic: &'static str) -> Self {
        Self {
            phase: "activating",
            diagnostic: Some(diagnostic),
            override_kind: Override::Target,
            rollback_attempts: 0,
        }
    }

    fn rollback(attempts: i64) -> Self {
        Self {
            phase: "rolling_back",
            diagnostic: None,
            override_kind: Override::Previous,
            rollback_attempts: attempts,
        }
    }
}

enum Step {
    Authorize {
        start: bool,
        plan: Option<String>,
        allowed: bool,
    },
    Main(String),
    Current(Value),
    Reload(Checkpoint),
    Restart(Checkpoint),
    RestartPending(bool),
    Bridge(Result<(), String>),
    CandidateStart(Result<(), String>),
    CandidateStop,
    Probe {
        port: u32,
        inventory: Value,
        outcome: Result<(), String>,
    },
}

fn authority(start: bool) -> Step {
    Step::Authorize {
        start,
        plan: None,
        allowed: true,
    }
}

fn frozen_authority(public: &Value) -> Step {
    Step::Authorize {
        start: true,
        plan: Some(public["plan_sha256"].as_str().unwrap().into()),
        allowed: true,
    }
}

fn healthy(port: u32, inventory: &Value) -> Step {
    Step::Probe {
        port,
        inventory: inventory.clone(),
        outcome: Ok(()),
    }
}

struct Script {
    steps: Mutex<VecDeque<Step>>,
    job: Value,
    authority: Value,
    state_path: PathBuf,
    override_path: PathBuf,
    previous_override: Vec<u8>,
    target_override: Vec<u8>,
    target_binary: PathBuf,
    candidate_config: PathBuf,
}

impl Script {
    fn install(fixture: &mut ReleaseFixture, steps: Vec<Step>) -> Arc<Self> {
        let (directory, release) = fixture.actor.paths(&fixture.job);
        let job_id = fixture.job["release_id"].as_str().unwrap();
        let config = fixture
            .actor
            .config
            .web_config_root
            .join(format!("automatic-{job_id}.json"));
        let target_binary = release.join("bin/forge-ide-web-host");
        let candidate_config = fixture
            .actor
            .config
            .web_config_root
            .join(format!("candidate-{job_id}.json"));
        let target_override = format!(
            "[Service]\nExecStart=\nExecStart={} serve --config {}\n",
            target_binary.display(),
            config.display(),
        )
        .into_bytes();
        let state_path = directory.join("state.json");
        let script = Arc::new(Self {
            steps: Mutex::new(steps.into_iter().collect()),
            job: fixture.job.clone(),
            authority: fixture.authority.clone(),
            state_path,
            override_path: fixture.actor.config.override_path.clone(),
            previous_override: std::fs::read(&fixture.actor.config.override_path).unwrap(),
            target_override,
            target_binary,
            candidate_config,
        });
        fixture.actor.system = Box::new(ScriptedSystem(script.clone()));
        let health = script.clone();
        fixture.actor.probe_factory = Arc::new(move |origin, port| {
            assert_eq!(origin, "https://portal.thedevex.com");
            let Step::Probe {
                port: expected,
                inventory,
                outcome,
            } = health.next("probe")
            else {
                panic!("probe occurred out of sequence");
            };
            assert_eq!(port, expected);
            Box::new(ScriptedProbe { inventory, outcome })
        });
        script
    }

    fn queue(&self) -> MutexGuard<'_, VecDeque<Step>> {
        self.steps.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn next(&self, method: &str) -> Step {
        self.queue()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected actor operation {method}"))
    }

    fn assert_complete(&self) {
        assert!(self.queue().is_empty(), "unexecuted actor operations");
    }

    fn assert_checkpoint(&self, expected: Checkpoint) {
        let state = decode(&std::fs::read(&self.state_path).unwrap()).unwrap();
        assert_eq!(state["phase"], expected.phase);
        if let Some(diagnostic) = expected.diagnostic {
            assert_eq!(state["activation_diagnostic_stage"], diagnostic);
            assert_eq!(state["restart_requested"], true);
        }
        assert_eq!(
            state["rollback_restart_attempts"],
            expected.rollback_attempts
        );
        assert_eq!(
            state["rollback_restart_requested"],
            expected.rollback_attempts > 0,
        );
        let bytes = std::fs::read(&self.override_path).unwrap();
        match expected.override_kind {
            Override::Target => assert_eq!(bytes, self.target_override),
            Override::Previous => assert_eq!(bytes, self.previous_override),
        }
    }
}

struct ScriptedSystem(Arc<Script>);

impl SystemPort for ScriptedSystem {
    fn call(&self, argv: &[String], _: f64, _: Option<&[u8]>) -> Result<Vec<u8>, String> {
        panic!("unexpected external command: {argv:?}");
    }

    fn show(&self, key: &str) -> Result<String, String> {
        panic!("unexpected system query: {key}");
    }

    fn authorize(
        &self,
        job: &Value,
        authority: &Value,
        start: bool,
        plan: Option<&str>,
    ) -> Result<bool, String> {
        let Step::Authorize {
            start: expected,
            plan: expected_plan,
            allowed,
        } = self.0.next("authorize")
        else {
            panic!("authorization occurred out of sequence");
        };
        assert_eq!(job, &self.0.job);
        assert_eq!(authority, &self.0.authority);
        assert_eq!(start, expected);
        assert_eq!(plan, expected_plan.as_deref());
        Ok(allowed)
    }

    fn current(&self) -> Result<Map<String, Value>, String> {
        let Step::Current(current) = self.0.next("current") else {
            panic!("current service observation occurred out of sequence");
        };
        Ok(current.as_object().unwrap().clone())
    }

    fn main_head(&self, _: &ActorConfig) -> Result<String, String> {
        let Step::Main(head) = self.0.next("main_head") else {
            panic!("main observation occurred out of sequence");
        };
        Ok(head)
    }

    fn reload(&self) -> Result<(), String> {
        let Step::Reload(expected) = self.0.next("reload") else {
            panic!("reload occurred out of sequence");
        };
        self.0.assert_checkpoint(expected);
        Ok(())
    }

    fn restart(&self) -> Result<(), String> {
        let Step::Restart(expected) = self.0.next("restart") else {
            panic!("restart occurred out of sequence");
        };
        self.0.assert_checkpoint(expected);
        Ok(())
    }

    fn restart_pending(&self) -> Result<bool, String> {
        let Step::RestartPending(pending) = self.0.next("restart_pending") else {
            panic!("pending job observation occurred out of sequence");
        };
        Ok(pending)
    }

    fn ensure_entry_bridge(&self) -> Result<(), String> {
        let Step::Bridge(result) = self.0.next("ensure_entry_bridge") else {
            panic!("entry bridge operation occurred out of sequence");
        };
        result
    }

    fn candidate_start(
        &self,
        _: &ActorConfig,
        release: &str,
        binary: &Path,
        config: &Path,
    ) -> Result<(), String> {
        let Step::CandidateStart(result) = self.0.next("candidate_start") else {
            panic!("candidate start occurred out of sequence");
        };
        assert_eq!(self.0.job["release_id"], release);
        assert_eq!(binary, self.0.target_binary);
        assert_eq!(config, self.0.candidate_config);
        let state = decode(&std::fs::read(&self.0.state_path).unwrap()).unwrap();
        assert_eq!(state["phase"], "candidate");
        result
    }

    fn candidate_stop(&self, release: &str) -> Result<(), String> {
        assert!(matches!(self.0.next("candidate_stop"), Step::CandidateStop));
        assert_eq!(self.0.job["release_id"], release);
        Ok(())
    }
}

struct ScriptedProbe {
    inventory: Value,
    outcome: Result<(), String>,
}

impl Probe for ScriptedProbe {
    fn check(&mut self, inventory: &Value, project: &str) -> Result<Map<String, Value>, String> {
        assert_eq!(project, "homelab");
        assert_eq!(inventory, &self.inventory);
        self.outcome.clone().map(|()| Map::new())
    }
}

fn observation(state: &Value, target: bool) -> Value {
    let mut value = if target {
        let binary =
            PathBuf::from(state["release"].as_str().unwrap()).join("bin/forge-ide-web-host");
        json!({"binary": binary, "config": state["live_config"]})
    } else {
        json!({"binary": state["before"]["binary"], "config": state["before"]["config"]})
    };
    value["pid"] = json!(42);
    value["process_binary"] = value["binary"].clone();
    value["service_type"] = json!("simple");
    value["active_state"] = json!("active");
    value["sub_state"] = json!("running");
    value["startup_job"] = json!(false);
    value
}

fn activation(state: &Value, public: &Value) -> Vec<Step> {
    vec![
        authority(true),
        Step::Main(state["job"]["commit_sha"].as_str().unwrap().into()),
        Step::Current(observation(state, false)),
        frozen_authority(public),
        Step::Reload(Checkpoint::activation("service_reload")),
        Step::Restart(Checkpoint::activation("service_restart")),
    ]
}

fn old_inventory() -> Value {
    Value::Object(
        CORE.iter()
            .map(|name| {
                (
                    format!("assets/{name}"),
                    json!({"sha256": sha(format!("old-{name}").as_bytes())}),
                )
            })
            .collect(),
    )
}

fn durable_receipt(fixture: &ReleaseFixture, status: &str) -> Value {
    let state = fixture.state();
    assert_eq!(state["phase"], status);
    let outcome = &state["outcome"];
    assert_eq!(outcome["status"], status);
    assert_eq!(outcome["receipt"]["unit"], UNIT);
    let path = fixture.actor.paths(&fixture.job).0.join("activation.json");
    let bytes = std::fs::read(path).unwrap();
    let document = decode(&bytes).unwrap();
    assert_eq!(outcome["receipt"]["activation_receipt_sha256"], sha(&bytes));
    assert_eq!(document["status"], status);
    assert_eq!(document["job"], fixture.job);
    assert_eq!(document["plan_sha256"], state["plan"]["plan_sha256"]);
    for flag in [
        "health_confirmed",
        "cleanup_confirmed",
        "rollback_confirmed",
        "entry_bridge_confirmed",
    ] {
        assert_eq!(document[flag], outcome["receipt"][flag], "{flag}");
    }
    outcome.clone()
}

fn clock(fixture: &mut ReleaseFixture, advance_on_sleep: Option<f64>) -> Arc<Mutex<Vec<f64>>> {
    let elapsed = Arc::new(Mutex::new(0.0));
    let wall = elapsed.clone();
    fixture.actor.clock = Arc::new(move || 1_800_000_000.0 + *wall.lock().unwrap());
    let monotonic = elapsed.clone();
    fixture.actor.monotonic = Arc::new(move || *monotonic.lock().unwrap());
    let waits = Arc::new(Mutex::new(Vec::new()));
    let captured = waits.clone();
    fixture.actor.sleep = Arc::new(move |delay| {
        let advance = advance_on_sleep.unwrap_or_else(|| panic!("unexpected wait of {delay}"));
        assert!(delay > 0.0);
        captured.lock().unwrap().push(delay);
        *elapsed.lock().unwrap() += advance;
    });
    waits
}

fn invoke(
    fixture: &mut ReleaseFixture,
    action: &str,
    plan: Option<&Value>,
) -> Result<Value, String> {
    fixture
        .actor
        .invoke(action, &fixture.job, plan, Some(&fixture.authority))
        .map(Value::Object)
}

#[test]
fn activation_waits_for_exact_process_and_replays_the_sealed_health_receipt() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let state = f.state();
    let mut steps = activation(&state, &plan);
    let target = observation(&state, true);
    let mut starting = target.clone();
    starting["process_binary"] = json!("/usr/lib/systemd/systemd-executor");
    starting["active_state"] = json!("activating");
    starting["sub_state"] = json!("start");
    let mut assigned = starting.clone();
    assigned["process_binary"] = Value::Null;
    assigned["startup_job"] = json!(true);
    steps.extend([
        Step::Current(starting),
        Step::Current(assigned),
        Step::Current(target),
        healthy(8788, &state["inventory"]),
        Step::Bridge(Ok(())),
        healthy(ENTRY_PORT, &state["inventory"]),
        authority(false),
        authority(true),
    ]);
    let script = Script::install(&mut f, steps);
    let waits = clock(&mut f, Some(0.05));

    let deployed = invoke(&mut f, "activate", Some(&plan)).unwrap();

    assert_eq!(deployed, durable_receipt(&f, "deployed"));
    assert_eq!(deployed["receipt"]["health_confirmed"], true);
    assert_eq!(deployed["receipt"]["entry_bridge_confirmed"], true);
    assert_eq!(deployed["receipt"]["rollback_confirmed"], false);
    assert_eq!(*waits.lock().unwrap(), [0.05, 0.05]);
    let bytes = std::fs::read(&script.state_path).unwrap();
    assert_eq!(invoke(&mut f, "reconcile", None).unwrap(), deployed);
    assert_eq!(invoke(&mut f, "activate", Some(&plan)).unwrap(), deployed);
    assert_eq!(std::fs::read(&script.state_path).unwrap(), bytes);
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.target_override
    );
    script.assert_complete();
}

#[test]
fn activation_main_advance_seals_superseded_without_touching_service() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let script = Script::install(&mut f, vec![authority(true), Step::Main("d".repeat(40))]);
    clock(&mut f, None);

    let superseded = invoke(&mut f, "activate", Some(&plan)).unwrap();

    assert_eq!(superseded, durable_receipt(&f, "superseded"));
    assert_eq!(superseded["receipt"]["health_confirmed"], false);
    assert_eq!(superseded["receipt"]["entry_bridge_confirmed"], false);
    assert_eq!(f.state()["restart_requested"], false);
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.previous_override
    );
    script.assert_complete();
}

#[test]
fn entry_bridge_failure_restores_and_attests_the_previous_portal() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let state = f.state();
    let target = observation(&state, true);
    let previous = observation(&state, false);
    let mut old_command_new_process = previous.clone();
    old_command_new_process["process_binary"] = target["binary"].clone();
    let mut steps = activation(&state, &plan);
    steps.extend([
        Step::Current(target.clone()),
        healthy(8788, &state["inventory"]),
        Step::Bridge(Err("entry service unavailable".into())),
        Step::Current(target),
        Step::Reload(Checkpoint::rollback(0)),
        Step::RestartPending(false),
        Step::Current(old_command_new_process),
        Step::Restart(Checkpoint::rollback(1)),
        Step::RestartPending(false),
        Step::Current(previous),
        healthy(8788, &old_inventory()),
        Step::Bridge(Ok(())),
        healthy(ENTRY_PORT, &old_inventory()),
    ]);
    let script = Script::install(&mut f, steps);
    clock(&mut f, None);

    let rollback = invoke(&mut f, "activate", Some(&plan)).unwrap();

    assert_eq!(rollback, durable_receipt(&f, "failed"));
    for flag in [
        "health_confirmed",
        "rollback_confirmed",
        "entry_bridge_confirmed",
    ] {
        assert_eq!(rollback["receipt"][flag], true, "{flag}");
    }
    assert_eq!(
        f.state()["activation_diagnostic_stage"],
        "live_health_failed"
    );
    assert_eq!(f.state()["rollback_restart_attempts"], 1);
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.previous_override
    );
    script.assert_complete();
}

#[test]
fn startup_timeout_returns_pending_then_reconciliation_proves_a_completed_rollback() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let state = f.state();
    let mut starting = observation(&state, true);
    starting["process_binary"] = Value::Null;
    starting["startup_job"] = json!(true);
    starting["active_state"] = json!("activating");
    starting["sub_state"] = json!("start-pre");
    let previous = observation(&state, false);
    let mut steps = activation(&state, &plan);
    steps.extend([
        Step::Current(starting.clone()),
        Step::Current(starting.clone()),
        Step::Current(starting),
        Step::Reload(Checkpoint::rollback(0)),
        Step::RestartPending(true),
        authority(false),
        Step::Current(previous.clone()),
        Step::Reload(Checkpoint::rollback(0)),
        Step::RestartPending(false),
        Step::Current(previous.clone()),
        Step::RestartPending(false),
        Step::Current(previous),
        healthy(8788, &old_inventory()),
        Step::Bridge(Ok(())),
        healthy(ENTRY_PORT, &old_inventory()),
    ]);
    let script = Script::install(&mut f, steps);
    let waits = clock(&mut f, Some(STARTUP_IDENTITY_SECONDS));

    let pending = invoke(&mut f, "activate", Some(&plan)).unwrap();

    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["receipt"]["operator_required"], false);
    assert_eq!(pending["receipt"]["cleanup_confirmed"], false);
    assert_eq!(
        f.state()["activation_diagnostic_stage"],
        "startup_identity_timeout"
    );
    assert_eq!(f.state()["phase"], "rolling_back");
    assert_eq!(*waits.lock().unwrap(), [0.05]);
    assert!(!script.state_path.with_file_name("activation.json").exists());

    let outcome = invoke(&mut f, "reconcile", None).unwrap();
    assert_eq!(outcome, durable_receipt(&f, "failed"));
    assert_eq!(outcome["receipt"]["rollback_confirmed"], true);
    assert_eq!(f.state()["rollback_restart_attempts"], 0);
    script.assert_complete();
}

#[test]
fn rollback_restart_allowance_survives_repeated_requests() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let prepared = f.state();
    let target = observation(&prepared, true);
    let mut old_command_new_process = observation(&prepared, false);
    old_command_new_process["process_binary"] = target["binary"].clone();
    let mut steps = Vec::new();
    for attempts in 0..=ROLLBACK_RESTART_LIMIT {
        steps.extend([
            authority(false),
            Step::Current(target.clone()),
            Step::Reload(Checkpoint::rollback(attempts)),
            Step::RestartPending(false),
            Step::Current(old_command_new_process.clone()),
        ]);
        if attempts < ROLLBACK_RESTART_LIMIT {
            steps.extend([
                Step::Restart(Checkpoint::rollback(attempts + 1)),
                Step::RestartPending(true),
            ]);
        }
    }
    let script = Script::install(&mut f, steps);
    clock(&mut f, None);
    for attempts in 1..=ROLLBACK_RESTART_LIMIT {
        let outcome = invoke(&mut f, "rollback", Some(&plan)).unwrap();
        assert_eq!(outcome["status"], "pending");
        assert_eq!(outcome["receipt"]["operator_required"], false);
        assert_eq!(f.state()["rollback_restart_attempts"], attempts);
    }

    let exhausted = invoke(&mut f, "rollback", Some(&plan)).unwrap();

    assert_eq!(exhausted["status"], "pending");
    assert_eq!(exhausted["receipt"]["operator_required"], true);
    assert_eq!(exhausted["receipt"]["rollback_confirmed"], false);
    assert_eq!(f.state()["phase"], "rolling_back");
    assert_eq!(
        f.state()["rollback_restart_attempts"],
        ROLLBACK_RESTART_LIMIT
    );
    assert!(!script.state_path.with_file_name("activation.json").exists());
    script.assert_complete();
}

#[test]
fn wrong_lease_altered_plan_and_unrelated_running_release_leave_the_journal_unchanged() {
    let mut f = release_fixture(4, 18);
    let plan = f.prepare();
    let state = f.state();
    let mut foreign = observation(&state, true);
    foreign["binary"] = json!(f
        .actor
        .config
        .releases_root
        .join("unrelated/bin/forge-ide-web-host"));
    let script = Script::install(
        &mut f,
        vec![
            Step::Authorize {
                start: true,
                plan: None,
                allowed: false,
            },
            authority(true),
            authority(false),
            Step::Current(foreign),
        ],
    );
    let raw = std::fs::read(&script.state_path).unwrap();

    assert_eq!(
        invoke(&mut f, "activate", Some(&plan)).unwrap_err(),
        "Release lease or capability is no longer current",
    );
    let mut altered = plan.clone();
    altered["plan_sha256"] = json!("e".repeat(64));
    assert_eq!(
        invoke(&mut f, "activate", Some(&altered)).unwrap_err(),
        "Release plan replay conflict",
    );
    assert_eq!(
        invoke(&mut f, "rollback", Some(&plan)).unwrap_err(),
        "Unrelated portal change prevents automatic rollback",
    );

    assert_eq!(std::fs::read(&script.state_path).unwrap(), raw);
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.previous_override
    );
    assert!(!script.state_path.with_file_name("activation.json").exists());
    script.assert_complete();
}

#[test]
fn unstaged_reconciliation_attests_the_existing_portal_without_a_restart() {
    let mut f = release_fixture(4, 18);
    let current = json!({
        "binary": f.actor.config.releases_root.join("portal-auto-old/bin/forge-ide-web-host"),
        "config": f.actor.config.web_config_root.join("live.json"),
    });
    let script = Script::install(
        &mut f,
        vec![
            authority(false),
            Step::Current(current),
            healthy(8788, &old_inventory()),
            Step::Bridge(Ok(())),
            healthy(ENTRY_PORT, &old_inventory()),
            authority(false),
        ],
    );
    clock(&mut f, None);

    let outcome = invoke(&mut f, "reconcile", None).unwrap();

    assert_eq!(outcome, durable_receipt(&f, "failed"));
    assert_eq!(outcome["receipt"]["process_started"], false);
    assert_eq!(outcome["receipt"]["rollback_confirmed"], true);
    assert_eq!(outcome["receipt"]["health_confirmed"], true);
    let raw = std::fs::read(&script.state_path).unwrap();
    assert_eq!(invoke(&mut f, "reconcile", None).unwrap(), outcome);
    assert_eq!(std::fs::read(&script.state_path).unwrap(), raw);
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.previous_override
    );
    script.assert_complete();
}

#[test]
fn interrupted_candidate_is_stopped_and_restaged_after_lease_check() {
    let mut f = release_fixture(4, 18);
    let public = f.prepare();
    let mut state = f.state();
    state["phase"] = json!("candidate");
    let path = f.actor.paths(&f.job).0.join("state.json");
    std::fs::write(&path, canonical(&state)).unwrap();
    let staged_files = state["inventory"].clone();
    let candidate_port = f.actor.config.candidate_port;
    let script = Script::install(
        &mut f,
        vec![
            authority(false),
            authority(true),
            Step::CandidateStop,
            Step::CandidateStart(Ok(())),
            healthy(u32::try_from(candidate_port).unwrap(), &staged_files),
            Step::CandidateStop,
            authority(false),
            authority(true),
        ],
    );
    clock(&mut f, None);

    let resumed = invoke(&mut f, "reconcile", Some(&public)).unwrap();

    assert_eq!(resumed, json!({"status": "planned", "plan": public}));
    assert_eq!(f.state()["phase"], "prepared");
    assert_eq!(f.state()["inventory"], staged_files);
    assert_eq!(invoke(&mut f, "reconcile", None).unwrap(), resumed);
    assert!(!path.with_file_name("activation.json").exists());
    assert_eq!(
        std::fs::read(&script.override_path).unwrap(),
        script.previous_override
    );
    script.assert_complete();
}

#[test]
fn failed_candidate_preserves_the_previous_portal_or_independent_change() {
    for independently_changed in [false, true] {
        let mut f = release_fixture(4, 18);
        let public = f.prepare();
        let mut state = f.state();
        state["phase"] = json!("candidate");
        let path = f.actor.paths(&f.job).0.join("state.json");
        std::fs::write(&path, canonical(&state)).unwrap();
        let mut current = observation(&state, false);
        if independently_changed {
            current["binary"] = json!(f
                .actor
                .config
                .releases_root
                .join("independent/bin/forge-ide-web-host"));
        }
        let mut steps = vec![
            authority(false),
            authority(true),
            Step::CandidateStop,
            Step::CandidateStart(Err("candidate start failed".into())),
            Step::CandidateStop,
            Step::Current(current),
        ];
        if !independently_changed {
            steps.extend([
                healthy(8788, &old_inventory()),
                Step::Bridge(Ok(())),
                healthy(ENTRY_PORT, &old_inventory()),
            ]);
        }
        let script = Script::install(&mut f, steps);
        clock(&mut f, None);

        let failed = invoke(&mut f, "reconcile", Some(&public)).unwrap();

        assert_eq!(failed, durable_receipt(&f, "failed"));
        assert_eq!(
            failed["receipt"]["health_confirmed"],
            !independently_changed
        );
        assert_eq!(
            failed["receipt"]["rollback_confirmed"],
            !independently_changed
        );
        assert_eq!(f.state()["restart_requested"], false);
        assert_eq!(
            std::fs::read(&script.override_path).unwrap(),
            script.previous_override
        );
        script.assert_complete();
    }
}

#[test]
fn activation_preconditions_detect_config_changes_before_service_effects() {
    for (file, expected) in [
        ("override", "Portal changed after preparation"),
        ("config", "Prepared live configuration changed"),
    ] {
        let mut f = release_fixture(4, 18);
        let plan = f.prepare();
        let state = f.state();
        let changed = if file == "override" {
            f.actor.config.override_path.clone()
        } else {
            PathBuf::from(state["live_config"].as_str().unwrap())
        };
        std::fs::write(&changed, b"fixture changed bytes").unwrap();
        let steps = vec![
            authority(true),
            Step::Main(state["job"]["commit_sha"].as_str().unwrap().into()),
            Step::Current(observation(&state, false)),
        ];
        let script = Script::install(&mut f, steps);
        clock(&mut f, None);

        assert_eq!(
            invoke(&mut f, "activate", Some(&plan)).unwrap_err(),
            expected
        );

        assert_eq!(f.state(), state);
        assert_eq!(std::fs::read(changed).unwrap(), b"fixture changed bytes");
        assert!(!script.state_path.with_file_name("activation.json").exists());
        script.assert_complete();
    }
}
