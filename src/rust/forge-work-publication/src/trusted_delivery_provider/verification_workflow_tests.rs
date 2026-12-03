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
