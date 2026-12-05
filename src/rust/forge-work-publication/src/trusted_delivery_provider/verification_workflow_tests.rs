use super::*;

fn fixture_spool_group(name: &str) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    assert_eq!(name, "jenkins");
    Some(std::fs::metadata("/proc/self").unwrap().gid())
}

fn stage_verification(fixture: &mut DeliveryFixture) -> Value {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    fixture.port.spool_group = fixture_spool_group;
    std::fs::create_dir_all(&fixture.port.config.spool_root).unwrap();
    std::fs::set_permissions(
        &fixture.port.config.spool_root,
        std::os::unix::fs::PermissionsExt::from_mode(0o750),
    )
    .unwrap();
    let bundle = fixture
        .port
        .config
        .state_root
        .join("actions")
        .join(PREPARE)
        .join("candidate.bundle");
    std::fs::create_dir_all(bundle.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&bundle)
        .unwrap();
    file.write_all(b"candidate bundle fixture").unwrap();
    let mut request = verify_request();
    request["branch_scope"] = json!("detached");
    request
}

fn parameters() -> Value {
    json!({
        "FORGE_ACTION_ID": ACTION,
        "FORGE_CANDIDATE_COMMIT": CANDIDATE,
        "FORGE_CANDIDATE_TREE": TREE,
        "FORGE_CORRELATION_ID": CORRELATION,
        "FORGE_EXPECTED_MAIN": BASE,
        "FORGE_GATE_MANIFEST": "e".repeat(64),
        "FORGE_WORKFLOW_ID": PREPARE,
    })
}

#[test]
fn lost_submission_acknowledgment_reuses_the_action_and_never_submits_twice() {
    let mut fixture = DeliveryFixture::new();
    let request = stage_verification(&mut fixture);
    let expected = parameters();
    let mut arguments: Vec<String> = expected
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| format!("{key}={}", value.as_str().unwrap()))
        .collect();
    arguments.sort();
    arguments.insert(0, fixture.port.config.jenkins_job.clone());
    let command: Vec<&str> = arguments.iter().map(String::as_str).collect();
    fixture.observation(vec![], vec![]);
    fixture.jenkins(
        "build",
        &command,
        Err(PublicationError::new("fixture_post_acknowledgment_lost")),
    );

    let outcome = fixture.port.verify(&request, &lease_ok).unwrap();
    assert_eq!(outcome["status"], "pending");
    assert_eq!(outcome["receipt"]["submission"], "uncertain");
    let journal = fixture.action_path("jenkins.json");
    let initial_path = fixture
        .port
        .config
        .spool_root
        .join(ACTION)
        .join("request.json");
    let initial_spool = std::fs::read(&initial_path).unwrap();
    let spool: Value = serde_json::from_slice(&initial_spool).unwrap();
    assert_eq!(spool["action_id"], ACTION);
    assert_eq!(spool["candidate_tree"], TREE);
    assert_eq!(spool["expected_main"], BASE);
    assert_eq!(spool["branch_scope"], "detached");
    assert_eq!(
        spool["bundle_sha256"],
        sha256_hex(b"candidate bundle fixture")
    );
    let initial_journal = std::fs::read(&journal).unwrap();
    let posted: Value = serde_json::from_slice(&initial_journal).unwrap();
    assert_eq!(posted["parameters"], expected);
    assert_eq!(posted["post_started"], true);
    fixture.assert_finished();

    // Another absence observation may mean the first POST is still in flight.
    // The fixture has no second submission command.
    fixture.observation(vec![], vec![]);
    let replay = fixture.port.verify(&request, &lease_ok).unwrap();
    assert_eq!(replay["status"], "pending");
    assert_eq!(replay["receipt"]["submission"], "reconciling");
    assert_eq!(std::fs::read(&journal).unwrap(), initial_journal);
    assert_eq!(std::fs::read(&initial_path).unwrap(), initial_spool);
    fixture.assert_finished();

    fixture.observation(
        vec![],
        vec![json!({
            "number":93,"queue_id":74,"building":true,"parameters":expected,
        })],
    );
    let running = fixture.port.verify(&request, &lease_ok).unwrap();
    assert_eq!(running["status"], "pending");
    assert_eq!(running["receipt"]["build_number"], 93);
    let bound: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(bound["parameters"], expected);
    assert_eq!(bound["queue_id"], 74);
    assert_eq!(bound["build_number"], 93);
    fixture.assert_finished();

    fixture.observation(
        vec![],
        vec![json!({
            "number":93,"queue_id":74,"building":false,"result":"SUCCESS","parameters":expected,
        })],
    );
    let unproven = fixture.port.verify(&request, &lease_ok).unwrap();
    assert_eq!(unproven["status"], "failed");
    assert_eq!(unproven["receipt"]["jenkins_result"], "SUCCESS");
    assert!(unproven["receipt"]["cleanup_confirmed"].is_null());
    assert_eq!(
        unproven["summary"],
        "The finished Jenkins build has no trusted verification receipt."
    );
    assert_eq!(std::fs::read(&initial_path).unwrap(), initial_spool);
    fixture.assert_finished();
}

#[test]
fn verification_rejects_conflicting_replay_and_cannot_follow_a_result_symlink() {
    let mut fixture = DeliveryFixture::new();
    let request = stage_verification(&mut fixture);
    let expected = parameters();
    let journal = fixture.action_path("jenkins.json");
    durable_json(
        &journal,
        &json!({
            "parameters":{"FORGE_ACTION_ID":"other-action"},"post_started":true,
        }),
        0o600,
    )
    .unwrap();
    let result = fixture.port.verify(&request, &|| {
        panic!("conflicting journal must fail before lease validation")
    });
    assert_eq!(
        result.unwrap_err().to_string(),
        "Jenkins replay intent changed"
    );
    fixture.assert_finished();

    durable_json(
        &journal,
        &json!({
            "parameters":expected,"post_started":true,"queue_id":74,"build_number":93,
        }),
        0o600,
    )
    .unwrap();
    let outside_result = fixture.root.join("fixture-outside-result");
    durable_json(
        &outside_result,
        &json!({"status":"passed","cleanup_confirmed":true}),
        0o600,
    )
    .unwrap();
    std::fs::create_dir_all(&fixture.port.config.results_root).unwrap();
    std::os::unix::fs::symlink(
        &outside_result,
        fixture
            .port
            .config
            .results_root
            .join(format!("{ACTION}.json")),
    )
    .unwrap();
    fixture.observation(
        vec![],
        vec![json!({
            "number":93,"queue_id":74,"building":false,"result":"SUCCESS","parameters":expected,
        })],
    );
    let result = fixture.port.verify(&request, &lease_ok);
    assert_eq!(result.unwrap_err().to_string(), "Unsafe delivery file");
    fixture.assert_finished();
}

/// Capture exactly the protected result-file read. Spooling, build observation,
/// request binding, and the decision to expose a successful pass run normally.
struct MainResult {
    path: PathBuf,
    bytes: Vec<u8>,
}

impl IoClient for MainResult {
    type Request = PassProofRead;
    type Response = Vec<u8>;
    type Error = WorkError;

    fn execute(&self, request: PassProofRead) -> Result<Vec<u8>, WorkError> {
        assert_eq!(
            request,
            PassProofRead::VerificationResult {
                path: self.path.clone()
            }
        );
        Ok(self.bytes.clone())
    }
}

#[test]
fn native_main_observation_requires_the_original_verifiers_explicit_success() {
    use forge_jenkins::native_policy::{
        native_gate_contract, native_stage_evidence, NATIVE_PROFILE,
    };

    let mut fixture = DeliveryFixture::new();
    let mut request = stage_verification(&mut fixture);
    fixture.port.config.verification_profile = NATIVE_PROFILE.into();
    request["verification_profile"] = json!(NATIVE_PROFILE);
    request["integration_base"] = request["candidate_commit"].clone();
    request["branch_scope"] = json!("main");
    request["gate_manifest_sha256"] = json!(native_gate_contract("main").unwrap());
    let params = fixture.port.parameters(&request).unwrap();
    let build = |running| json!({"number":93,"queue_id":74,"building":running,"result":"SUCCESS","parameters":params});
    fixture.observation(vec![], vec![build(true)]);
    assert_eq!(
        fixture.port.verify(&request, &lease_ok).unwrap()["status"],
        "pending"
    );

    let spool = fixture
        .port
        .config
        .spool_root
        .join(ACTION)
        .join("request.json");
    let bytes = std::fs::read(spool).unwrap();
    let mut full: Value = serde_json::from_slice(&bytes).unwrap();
    let plan = contract_for_config(&fixture.port.config)
        .unwrap()
        .plan("main")
        .unwrap();
    full["checks"] = json!(plan
        .checks
        .iter()
        .enumerate()
        .map(|(index, argv)| json!({"index":index,"argv":argv,"returncode":0}))
        .collect::<Vec<_>>());
    full["coverage"] = plan.coverage().unwrap();
    full["cleanup_confirmed"] = json!(true);
    full["request_sha256"] = json!(sha256_hex(&bytes));
    full["status"] = json!("passed");
    full["log_sha256"] = json!("a".repeat(64));
    let phases = native_stage_evidence("main", &full["checks"], None).unwrap();
    for key in ["passed_kinds", "failure_kind", "phase_results"] {
        full[key] = phases[key].clone();
    }
    let path = fixture
        .port
        .config
        .results_root
        .join(format!("{ACTION}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(&path).unwrap();

    for explicit_success in [false, true] {
        if explicit_success {
            full["failure"] = Value::Null;
        }
        let raw = serde_json::to_vec(&full).unwrap();
        fixture.port.pass_files = Box::new(MainResult {
            path: path.clone(),
            bytes: raw.clone(),
        });
        fixture.observation(vec![], vec![build(false)]);
        let observed = fixture.port.verify(&request, &lease_ok);
        if explicit_success {
            let observed = observed.unwrap();
            assert_eq!(observed["status"], "passed");
            assert_eq!(
                observed["receipt"]["check_receipt_sha256"],
                sha256_hex(&raw)
            );
            assert_eq!(
                observed["receipt"]["phase_results"],
                phases["phase_results"]
            );
        } else {
            assert_eq!(
                observed.unwrap_err().to_string(),
                "native main receipt lacks a successful completion"
            );
        }
        fixture.assert_finished();
    }
}

#[test]
fn interrupted_spool_copy_resumes_without_replacing_a_committed_verifier_input() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let mut fixture = DeliveryFixture::new();
    let request = stage_verification(&mut fixture);
    let packet = fixture.port.config.spool_root.join(ACTION);
    std::fs::create_dir(&packet).unwrap();
    std::fs::set_permissions(&packet, std::fs::Permissions::from_mode(0o750)).unwrap();
    let bundle = packet.join("candidate.bundle");
    // The old uncommitted format could leave only the beginning of the frozen file.
    std::fs::write(&bundle, b"candidate ").unwrap();
    std::fs::set_permissions(&bundle, std::fs::Permissions::from_mode(0o440)).unwrap();
    let (_, first) = fixture.port.submission(&request).unwrap();
    assert_eq!(std::fs::read(&bundle).unwrap(), b"candidate bundle fixture");
    let manifest = packet.join("request.json");
    let ids = || [&bundle, &manifest].map(|p| std::fs::metadata(p).unwrap().ino());
    let original = ids();
    let next = packet.join(".forge-packet-next");
    std::fs::hard_link(&manifest, &next).unwrap();
    assert_eq!(std::fs::metadata(&manifest).unwrap().nlink(), 2);
    assert_eq!(fixture.port.submission(&request).unwrap().1, first);
    assert_eq!(ids(), original);
    assert!(!next.exists());
    assert_eq!(std::fs::metadata(&manifest).unwrap().nlink(), 1);
    // Even an authorized replay cannot repair or rebind an already visible request.
    std::fs::remove_file(&bundle).unwrap();
    assert!(fixture.port.submission(&request).is_err());
    assert!(!bundle.exists());
    assert_eq!(std::fs::metadata(&manifest).unwrap().ino(), original[1]);
    fixture.assert_finished();
}

#[test]
fn an_unconfirmed_lease_or_a_conflicting_spool_never_launches_verification() {
    use std::os::unix::fs::PermissionsExt;
    let mut fixture = DeliveryFixture::new();
    let request = stage_verification(&mut fixture);
    let packet = fixture.port.config.spool_root.join(ACTION);
    assert!(fixture
        .port
        .verify(&request, &|| Err(DeliveryError::value("lease lost")))
        .is_err());
    assert!(!packet.exists());
    std::fs::create_dir(&packet).unwrap();
    std::fs::set_permissions(&packet, std::fs::Permissions::from_mode(0o750)).unwrap();
    let lock = std::fs::File::open(&packet).unwrap();
    lock.lock().unwrap();
    assert!(matches!(
        fixture.port.verify(&request, &lease_ok),
        Err(DeliveryError::Unavailable(_))
    ));
    assert!(!packet.join("request.json").exists());
    lock.unlock().unwrap();
    let bundle = packet.join("candidate.bundle");
    std::fs::write(&bundle, b"other").unwrap();
    std::fs::set_permissions(&bundle, std::fs::Permissions::from_mode(0o440)).unwrap();
    assert!(fixture.port.verify(&request, &lease_ok).is_err());
    assert_eq!(std::fs::read(bundle).unwrap(), b"other");
    assert!(!packet.join("request.json").exists());
    fixture.assert_finished();
}
