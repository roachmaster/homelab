//! Reviewed verification bindings and re-observation of saved hosted actions.

use super::*;

fn retain_reviewed_binding(fixture: &mut Fixture) -> Value {
    let head = fixture.binding["request"]["candidate_commit"].clone();
    let scope = &mut fixture.binding["scope"];
    scope["owner_id"] = json!("fixture-owner");
    scope["attempt_id"] = json!("10000000-0000-4000-8000-000000000006");
    fixture.binding["transport_sha256"] = json!(bind_transport(fixture));
    write_json(&fixture.path("native-binding.json"), &fixture.binding).unwrap();
    write_json(
        &fixture.owner.index_path(REVIEW).unwrap(),
        &json!({"version":fixture.owner.version,"action_id":ACTION}),
    )
    .unwrap();
    let manifest = json!({
        "review_id": REVIEW, "task_id": TASK, "candidate_commit": head,
        "checks_passed":true, "native_ci": fixture.binding,
    });
    std::fs::create_dir_all(fixture.owner.candidates.directory(REVIEW).unwrap()).unwrap();
    fixture
        .owner
        .candidates
        .record(&json!({"review_id": REVIEW}), &manifest)
        .unwrap();
    json!({
        "source_review_id": REVIEW, "review_id": REVIEW, "task_id": TASK,
        "candidate_commit": head, "integration_base": "b".repeat(40),
    })
}

#[test]
fn reviewed_binding_exposes_an_exact_completed_build_and_refuses_retargeting() {
    let mut fixture = Fixture::new();
    let mut job = retain_reviewed_binding(&mut fixture);
    let result = fixture.terminal(None, true);
    fixture.script([Ok(true), Ok(true)], [Exchange::Observe(Ok(result))]);
    assert!(fixture.run(30.0).unwrap().checks_passed);

    let reference = fixture.owner.build_reference(&job).unwrap();
    assert_eq!(reference["provider"], "jenkins");
    assert_eq!(reference["action_id"], ACTION);
    assert_eq!(reference["build_number"], 13);
    assert_eq!(reference["queue_id"], 7);

    job["candidate_commit"] = json!("b".repeat(40));
    assert_eq!(
        fixture.owner.build_reference(&job).unwrap_err().code(),
        "native_ci_existing_binding_required"
    );
    assert!(fixture.exchanges.lock().unwrap().is_empty());
}

#[test]
fn failed_or_unclean_observations_keep_failure_context_without_a_completed_build_reference() {
    let mut fixture = Fixture::new();
    let job = retain_reviewed_binding(&mut fixture);
    for (status, cleanup, number) in [
        ("pending", true, 13),
        ("failed", true, 13),
        ("passed", false, 13),
        ("passed", true, 0),
    ] {
        write_json(
            &fixture.path("observation.json"),
            &json!({"status":status,"receipt":{"build_number":number,"queue_id":7,"cleanup_confirmed":cleanup}}),
        )
        .unwrap();
        assert_eq!(
            fixture.owner.build_reference(&job).unwrap_err().code(),
            "native_ci_completed_build_required"
        );
        let context = fixture.owner.failure_context(&job).unwrap();
        if number > 0 {
            let context = context.unwrap();
            assert_eq!(context["build"]["action_id"], ACTION);
            assert_eq!(context["build"]["build_number"], number);
            assert_eq!(context["tested_candidate"], job["candidate_commit"]);
        } else {
            assert!(context.is_none());
        }
    }
}

#[test]
fn scoped_action_rejects_drift_in_configured_commands_and_frozen_logical_policy() {
    let mut fixture = Fixture::new();
    fixture.owner.contract = CiGateContractFactory::new(SCOPED_PROFILE).unwrap().create();
    fixture.owner.version = binding_version(SCOPED_PROFILE).unwrap();
    let plan = fixture.owner.contract.plan("detached").unwrap();
    fixture.owner.config.checks = plan.checks.clone();
    fixture.owner.config.required_hosted_checks = plan.required_hosted_checks();
    let mut binding = fixture.binding.clone();
    binding["version"] = json!(fixture.owner.version);
    binding["request"]["verification_profile"] = json!(SCOPED_PROFILE);
    binding["transport_sha256"] = json!(bind_transport(&fixture));
    binding["logical_checks"] = json!(plan.logical_checks);
    binding["policy_required_hosted_checks"] = json!(plan.logical_checks);
    let path = fixture.path("native-binding.json");
    write_json(&path, &binding).unwrap();
    assert_eq!(fixture.owner.read_binding(ACTION).unwrap(), binding);

    fixture.owner.config.checks.clear();
    assert_eq!(
        fixture.owner.read_binding(ACTION).unwrap_err().code(),
        "native_ci_configured_scope_changed"
    );
    fixture.owner.config.checks = plan.checks;
    binding["logical_checks"] = json!(["different-gate"]);
    write_json(&path, &binding).unwrap();
    assert_eq!(
        fixture.owner.read_binding(ACTION).unwrap_err().code(),
        "native_ci_policy_scope_changed"
    );
}

struct ReadOpenPr {
    head: String,
    branch: String,
    calls: Arc<Mutex<usize>>,
}

impl CommandExecutor for ReadOpenPr {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert_eq!(
            argv,
            [
                "/usr/bin/gh",
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "--header",
                "Accept: application/vnd.github+json",
                "repos/fixture/project/pulls/24",
            ]
        );
        assert!(cwd.is_none());
        assert!(data.is_none());
        assert_eq!(timeout, 60.0);
        *self.calls.lock().unwrap() += 1;
        Ok(serde_json::to_vec(&json!({
            "number":24, "html_url":"https://github.com/fixture/project/pull/24",
            "state":"open", "merged_at":null,
            "head": {"ref":self.branch,"sha":self.head,"repo":{"full_name":"fixture/project"}},
            "base": {"ref":"main","repo":{"full_name":"fixture/project"}},
        }))
        .unwrap())
    }
}

fn hosted_job(fixture: &mut Fixture) -> (Value, Arc<Mutex<usize>>) {
    let calls = Arc::new(Mutex::new(0));
    let head = fixture.binding["request"]["candidate_commit"]
        .as_str()
        .unwrap()
        .to_string();
    fixture.owner.client = Some(GitHubPullRequestClient::new(
        fixture.owner.config.clone(),
        Box::new(ReadOpenPr {
            head: head.clone(),
            branch: format!("forge/task-{REVIEW}"),
            calls: calls.clone(),
        }),
    ));
    (
        json!({
            "project_alias":"homelab", "target_publication_id": REVIEW,
            "candidate_commit":head, "pr_url":"https://github.com/fixture/project/pull/24",
        }),
        calls,
    )
}

#[test]
fn hosted_observation_keeps_the_saved_action_when_pending_then_complete() {
    let mut fixture = Fixture::new();
    let (job, pr_reads) = hosted_job(&mut fixture);
    let journal = fixture.path("jenkins.json");
    assert_eq!(
        fixture
            .owner
            .observe_saved_action(&job, &fixture.binding)
            .unwrap_err()
            .code(),
        "native_ci_submission_journal_required",
    );
    assert_eq!(*pr_reads.lock().unwrap(), 0);

    write_json(&journal, &json!({"post_started":true,"queue_id":7})).unwrap();
    let initial = std::fs::read(&journal).unwrap();
    let passed = fixture.terminal(None, true);
    fixture.trace.lock().unwrap().bindings.extend([
        json!({"active":true,"candidate_commit":job["candidate_commit"]}),
        json!({"active":true,"candidate_commit":job["candidate_commit"]}),
    ]);
    fixture.script(
        [],
        [
            Exchange::Observe(Ok(json!({"status":"pending", "receipt":{"queue_id":7}}))),
            Exchange::Observe(Ok(passed)),
        ],
    );

    let pending = fixture
        .owner
        .observe_saved_action(&job, &fixture.binding)
        .unwrap();
    assert_eq!(pending.status, "pending");
    assert_eq!(
        pending.checks.len(),
        fixture
            .owner
            .contract
            .plan("detached")
            .unwrap()
            .logical_checks
            .len()
    );
    assert!(pending
        .checks
        .iter()
        .all(|check| check["status"] == "pending"
            && check["action_id"] == ACTION
            && check["queue_id"] == 7));

    let completed = fixture
        .owner
        .observe_saved_action(&job, &fixture.binding)
        .unwrap();
    assert_eq!(completed.status, "passed");
    assert!(completed
        .checks
        .iter()
        .all(|check| check["status"] == "success"
            && check["action_id"] == ACTION
            && check["head_sha"] == job["candidate_commit"]
            && check["build_number"] == 13));
    assert_eq!(std::fs::read(&journal).unwrap(), initial);
    assert!(!fixture.path("cancel-intent.json").exists());
    assert!(fixture.exchanges.lock().unwrap().is_empty());
    assert!(fixture.trace.lock().unwrap().bindings.is_empty());
    assert_eq!(*pr_reads.lock().unwrap(), 2);
}

#[test]
fn hosted_observation_denies_candidate_drift_and_cancels_a_confirmed_inactive_source() {
    for active in [true, false] {
        let mut fixture = Fixture::new();
        let (job, pr_reads) = hosted_job(&mut fixture);
        write_json(&fixture.path("jenkins.json"), &json!({"post_started":true})).unwrap();
        fixture.trace.lock().unwrap().bindings.push_back(json!({
            "active":active,
            "candidate_commit":if active { json!("b".repeat(40)) } else { job["candidate_commit"].clone() },
        }));
        fixture.script([], [Exchange::Observe(Ok(json!({"status":"pending"})))]);
        if !active {
            fixture.script([], [Exchange::Cancel(Ok(confirmation()))]);
        }
        let error = fixture
            .owner
            .observe_saved_action(&job, &fixture.binding)
            .unwrap_err();
        assert_eq!(
            error.code(),
            if active {
                "native_ci_candidate_changed"
            } else {
                "native_ci_source_inactive"
            }
        );
        assert_eq!(fixture.path("cancel-intent.json").exists(), !active);
        if !active {
            assert_eq!(fixture.read("cancel-observation.json"), confirmation());
        }
        assert_eq!(*pr_reads.lock().unwrap(), 0);
        assert!(fixture.exchanges.lock().unwrap().is_empty());
        assert!(fixture.trace.lock().unwrap().bindings.is_empty());
    }
}
