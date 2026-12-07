use super::*;
use crate::publication::trusted_delivery::native_action_id;

const ATTEMPT: &str = "10000000-0000-4000-8000-000000000006";

struct RecoveryStore {
    scope: Value,
    current: VecDeque<Result<Value, PublicationError>>,
}

impl NativeCiStorePort for RecoveryStore {
    fn native_ci_binding(&mut self, scope: &Value) -> Result<Value, PublicationError> {
        assert_eq!(scope, &self.scope);
        self.current
            .pop_front()
            .expect("unexpected action ownership lookup")
    }

    fn review_renew(&mut self, _job: &Value) -> Result<bool, PublicationError> {
        panic!("reconciliation must not renew a historical review")
    }

    fn native_ci_acquire_context(&mut self, _job: &Value) -> Result<Value, PublicationError> {
        panic!("reconciliation must not claim a new review")
    }

    fn native_branch_published(
        &mut self,
        _job: &Value,
        _receipt: &Value,
    ) -> Result<Value, PublicationError> {
        panic!("cleanup reconciliation must not publish a branch")
    }

    fn native_agent_branch_published(
        &mut self,
        _job: &Value,
        _receipt: &Value,
    ) -> Result<Value, PublicationError> {
        panic!("cleanup reconciliation must not publish an agent branch")
    }

    fn task_branch_scope(
        &mut self,
        _project: &str,
        _task: &str,
    ) -> Result<Option<Value>, PublicationError> {
        panic!("cleanup reconciliation must not resolve a new branch")
    }

    fn record_jenkins_stage_evidence(
        &mut self,
        _evidence: &Value,
        _chunks: &[Value],
    ) -> Result<Value, PublicationError> {
        panic!("cleanup reconciliation must not record verification passes")
    }
}

fn current_binding(fixture: &mut Fixture) {
    fixture.binding["scope"]["owner_id"] = json!("fixture-owner");
    fixture.binding["scope"]["attempt_id"] = json!(ATTEMPT);
    fixture.binding["transport_sha256"] = json!(bind_transport(fixture));
    write_json(&fixture.path("native-binding.json"), &fixture.binding).unwrap();
}

fn ownership(scope: &Value, active: bool, state: &str) -> Value {
    let mut result = scope.clone();
    result["active"] = json!(active);
    result["state"] = json!(state);
    result
}

fn store(
    fixture: &mut Fixture,
    replies: impl IntoIterator<Item = Result<Value, PublicationError>>,
) {
    fixture.owner.store = Box::new(RecoveryStore {
        scope: fixture.binding["scope"].clone(),
        current: replies.into_iter().collect(),
    });
}

#[test]
fn startup_reconciliation_resumes_a_cleanup_intent_through_confirmation() {
    let mut fixture = Fixture::new();
    current_binding(&mut fixture);
    let scope = fixture.binding["scope"].clone();
    let inactive = ownership(&scope, false, "inactive");
    store(&mut fixture, [Ok(inactive)]);
    fixture.exchanges.lock().unwrap().extend([
        Exchange::Cancel(Ok(json!({
            "status":"pending", "receipt":{"provider":"jenkins","queue_id": 7},
        }))),
        Exchange::Cancel(Ok(confirmation())),
    ]);
    let actions = fixture.owner.delivery.config.state_root.join("actions");
    let link = actions.join(WORKFLOW);
    std::os::unix::fs::symlink(fixture.path("native-binding.json").parent().unwrap(), link)
        .unwrap();
    assert_eq!(
        fixture.owner.reconcile_once(0).unwrap_err().code(),
        "Invalid native CI reconciliation batch"
    );

    fixture.owner.reconcile_once(16).unwrap();
    let first = fixture.read("cancel-intent.json");
    assert_eq!(first["action_id"], ACTION);
    assert_eq!(first["scope"], scope);
    assert_eq!(fixture.read("cancel-observation.json")["status"], "pending");
    assert_eq!(fixture.exchanges.lock().unwrap().len(), 1);

    fixture.owner.reconcile_once(16).unwrap();
    assert_eq!(fixture.read("cancel-intent.json"), first);
    assert_eq!(fixture.read("cancel-observation.json"), confirmation());
    assert!(fixture.exchanges.lock().unwrap().is_empty());
    fixture.owner.reconcile_once(16).unwrap();
    assert_eq!(fixture.read("cancel-observation.json"), confirmation());
}

#[test]
fn reconciliation_keeps_active_work_and_coalesces_repeated_identity_errors() {
    let mut fixture = Fixture::new();
    current_binding(&mut fixture);
    let pending = ownership(&fixture.binding["scope"], true, "active");
    let mut changed = pending.clone();
    changed["candidate_commit"] = json!("b".repeat(40));
    store(
        &mut fixture,
        [
            Ok(pending),
            Ok(changed.clone()),
            Ok(changed.clone()),
            Ok(changed),
        ],
    );

    fixture.owner.reconcile_once(16).unwrap();
    assert!(fixture.owner.reconciliation_warnings.is_empty());
    assert!(!fixture.path("cancel-intent.json").exists());

    fixture.owner.reconcile_once(16).unwrap();
    fixture.owner.reconcile_once(16).unwrap();
    let warning = &fixture.owner.reconciliation_warnings[ACTION];
    assert_eq!(warning.0 .0, "native_ci_candidate_changed");
    assert_eq!(warning.2, 1);
    assert!(!fixture.path("cancel-intent.json").exists());
    assert!(!fixture.path("cancel-observation.json").exists());

    fixture.trace.lock().unwrap().now = 61.0;
    fixture.owner.reconcile_once(16).unwrap();
    assert_eq!(fixture.owner.reconciliation_warnings[ACTION].2, 0);
    assert!(fixture.exchanges.lock().unwrap().is_empty());
}

fn retired_binding(fixture: &mut Fixture) -> (String, PathBuf) {
    current_binding(fixture);
    let digest = "e".repeat(64);
    fixture.binding["transport_sha256"] = json!(digest);
    fixture.binding["native_gate_manifest_sha256"] = json!("d".repeat(64));
    let scope = fixture.binding["scope"].clone();
    let mut identity = scope.clone();
    identity["candidate_commit"] = fixture.binding["request"]["candidate_commit"].clone();
    identity["candidate_tree"] = json!("c".repeat(40));
    identity["native_gate_manifest_sha256"] =
        fixture.binding["native_gate_manifest_sha256"].clone();
    let action = native_action_id(VERSION, &identity).unwrap();
    let prepare = Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle");
    let mut request = scope.clone();
    request["action_id"] = json!(action);
    request["prepare_action_id"] = json!(prepare.to_string());
    request["candidate_commit"] = identity["candidate_commit"].clone();
    request["candidate_tree"] = identity["candidate_tree"].clone();
    request["integration_base"] = json!("b".repeat(40));
    request["gate_manifest_sha256"] = json!("f".repeat(64));
    request["verification_profile"] = json!(LEGACY_PROFILE);
    request["branch_scope"] = json!("detached");
    fixture.binding["request"] = request;
    let directory = fixture.owner.directory(&action).unwrap();
    write_json(&directory.join("native-binding.json"), &fixture.binding).unwrap();
    write_json(
        &directory.join("cancel-intent.json"),
        &json!({
            "version": VERSION, "action_id": action, "scope": scope,
        }),
    )
    .unwrap();
    write_json(
        &directory.join("cancel-observation.json"),
        &json!({
            "status": "cancelled",
            "receipt": {"provider":"jenkins", "target_action_id":action, "process_started":false},
        }),
    )
    .unwrap();
    write_json(
        &directory.join("observation.json"),
        &json!({
            "status": "pending", "receipt": {},
        }),
    )
    .unwrap();
    (action, directory)
}

#[test]
fn retired_transport_is_accepted_only_for_an_exact_inactive_never_submitted_action() {
    let mut fixture = Fixture::new();
    let (action, directory) = retired_binding(&mut fixture);
    let scope = fixture.binding["scope"].clone();
    let plan = fixture.owner.plan(&fixture.binding).unwrap();
    let spool = fixture.owner.delivery.config.spool_root.join(&action);
    let request_path = spool.join("request.json");
    let expected = json!({
        "version": plan.result_version(),
        "action_id": action,
        "workflow_id": WORKFLOW,
        "project_alias": "homelab",
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "c".repeat(40),
        "expected_main": "b".repeat(40),
        "gate_manifest_sha256": "f".repeat(64),
        "verification_profile": LEGACY_PROFILE,
        "correlation_id": CORRELATION,
        "branch_scope": "detached",
        "bundle_sha256": "a".repeat(64),
    });
    write_json(&request_path, &expected).unwrap();
    let active = ownership(&scope, true, "active");
    let mut wrong_scope = ownership(&scope, false, "inactive");
    wrong_scope["review_id"] = json!(ATTEMPT);
    let inactive = ownership(&scope, false, "superseded");
    store(&mut fixture, [Ok(active), Ok(wrong_scope), Ok(inactive)]);
    assert!(!fixture.owner.historical_terminal(&directory));
    assert!(!fixture.owner.historical_terminal(&directory));
    assert!(fixture.owner.historical_terminal(&directory));

    let journal = directory.join("jenkins.json");
    std::os::unix::fs::symlink(directory.join("missing"), &journal).unwrap();
    assert!(!fixture.owner.historical_terminal(&directory));
    std::fs::remove_file(journal).unwrap();
    for (key, replacement) in [
        ("correlation_id", json!(ATTEMPT)),
        ("bundle_sha256", json!("bad digest")),
        ("unexpected", json!(true)),
    ] {
        let mut changed = expected.clone();
        changed[key] = replacement;
        write_json(&request_path, &changed).unwrap();
        assert!(!fixture.owner.historical_terminal(&directory));
    }
    assert!(fixture.exchanges.lock().unwrap().is_empty());
}
