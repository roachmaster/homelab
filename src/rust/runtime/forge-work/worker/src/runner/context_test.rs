use super::*;
use crate::worker::contexts::{
    ExternalReviewContext, PeerReviewContext, ReviewContext, WorkflowFeedbackContext,
};

const WORKFLOW: &str = "55555555-5555-4555-8555-555555555555";
const REVIEW: &str = "66666666-6666-4666-8666-666666666666";

fn assert_read_only(path: &Path, content: &[u8]) {
    assert_eq!(std::fs::read(path).unwrap(), content);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o400);
}

fn reviewer(f: &mut Fixture) {
    f.lease.mode = "review".into();
    f.lease.recipe["mode"] = json!("review");
}

#[test]
fn independent_review_stages_only_the_admitted_peer_target_and_disables_continuation() {
    let mut f = Fixture::new();
    reviewer(&mut f);
    f.lease.workflow_id = Some(WORKFLOW.into());
    f.lease.workflow_review_id = Some(REVIEW.into());
    let content = b"{\"version\":1,\"summary\":\"Bound review material\"}".to_vec();
    let digest = sha256_hex(&content);
    f.lease.review_target_sha256 = Some(digest.clone());
    let mut contexts = InvocationContexts {
        peer: Some(PeerReviewContext {
            content: b"changed in transit".to_vec(),
            sha256: digest.clone(),
            workflow_id: WORKFLOW.into(),
            workflow_review_id: REVIEW.into(),
            target_kind: "code".into(),
        }),
        verdict_retry_note: Some("Retry with the previously reviewed evidence.".into()),
        ..Default::default()
    };
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    let err = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap_err();
    assert_eq!(error_outcome(&err).0, "needs_reconcile");
    let scratch = f.config.state_root.join("attempts").join(ATTEMPT);
    assert!(!scratch.join("agent-review.json").exists());

    contexts.peer.as_mut().unwrap().content = content.clone();
    let invocation = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap();
    assert!(invocation.session.is_none());
    assert!(invocation.argv.iter().any(|arg| arg == "--ephemeral"));
    assert_eq!(
        invocation.readonly_files,
        [scratch.join("agent-review.json")]
    );
    assert_read_only(&invocation.readonly_files[0], &content);
    let prompt = String::from_utf8(invocation.stdin).unwrap();
    assert!(prompt.contains("/run/forge-coding-attempt/agent-review.json"));
    assert!(prompt.contains(&digest));
    assert!(prompt.contains("Retry with the previously reviewed evidence."));
    assert_eq!(f.calls.borrow().sessions, ["prepare"]);
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn external_plan_review_rejects_code_authority_and_stages_its_bound_packet() {
    let mut f = Fixture::new();
    reviewer(&mut f);
    let plan = "External plan result";
    let mut packet = json!({
        "version": 1,
        "kind": "external_database_review",
        "workflow_id": WORKFLOW,
        "review_id": REVIEW,
        "reviewer_task_id": f.lease.task_id,
        "reviewer_profile": f.lease.agent_profile,
        "target_kind": "plan",
        "source_task_id": "99999999-9999-4999-8999-999999999999",
        "source_assignment_id": "abababab-abab-4bab-8bab-abababababab",
        "source_sha256": sha256_hex(plan.as_bytes()),
        "source_revision": 1,
        "source_base_revision": f.lease.base_revision,
        "review_base_revision": f.lease.base_revision,
        "request_prompt": "Review the proposed repair",
        "acceptance_criteria": "No publication authority",
        "source_content": plan,
        "approved_plan": null,
        "candidate": {"unexpected": "code authority"},
        "required_attestations": []
    });
    let external = |value: &serde_json::Value| {
        let content = serde_json::to_vec(value).unwrap();
        ExternalReviewContext {
            sha256: sha256_hex(&content),
            content,
            reviewer_task_id: f.lease.task_id.clone(),
            review_id: REVIEW.into(),
            workflow_id: WORKFLOW.into(),
            target_kind: "plan".into(),
        }
    };
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    let mut contexts = InvocationContexts {
        external: Some(external(&packet)),
        ..Default::default()
    };
    let err = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap_err();
    assert_eq!(error_outcome(&err).1, "External review target changed.");
    let scratch = f.config.state_root.join("attempts").join(ATTEMPT);
    assert!(!scratch.join("external-review.json").exists());

    packet["candidate"] = serde_json::Value::Null;
    let expected = external(&packet);
    contexts.external = Some(expected.clone());
    let invocation = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap();
    assert!(invocation.session.is_none());
    assert_eq!(
        invocation.readonly_files,
        [scratch.join("external-review.json")]
    );
    assert_read_only(&invocation.readonly_files[0], &expected.content);
    let prompt = String::from_utf8(invocation.stdin).unwrap();
    assert!(prompt.contains("/run/forge-coding-attempt/external-review.json"));
    assert!(prompt.contains(&expected.sha256));
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn repair_invocation_requires_and_stages_both_bound_feedback_packets() {
    let mut f = Fixture::new();
    let content = b"{\"finding_ids\":[\"bug-17\"]}".to_vec();
    let digest = sha256_hex(&content);
    let verdict = b"{\"decision\":\"revise\"}".to_vec();
    let verdict_digest = sha256_hex(&verdict);
    f.lease.feedback_id = Some("repair-feedback-fixture".into());
    f.lease.feedback_sha256 = Some(digest.clone());
    f.lease.workflow_id = Some(WORKFLOW.into());
    f.lease.workflow_feedback_review_id = Some(REVIEW.into());
    f.lease.workflow_feedback_sha256 = Some(verdict_digest.clone());
    let mut runner = f.runner(true, false);
    runner.prepare().unwrap();
    let err = runner
        .invocation(
            &f.lease,
            &f.workspace,
            false,
            &InvocationContexts::default(),
        )
        .unwrap_err();
    assert_eq!(
        error_outcome(&err).1,
        "The admitted repair feedback is unavailable."
    );

    let contexts = InvocationContexts {
        feedback: Some(ReviewContext {
            content: content.clone(),
            sha256: digest,
            feedback_id: f.lease.feedback_id.clone(),
            finding_ids: vec!["bug-17".into()],
            legacy_resume_note: "Preserve all checks.".into(),
            build: None,
            author_handoff: None,
        }),
        peer_feedback: Some(WorkflowFeedbackContext {
            content: verdict.clone(),
            sha256: verdict_digest,
            workflow_id: WORKFLOW.into(),
            workflow_review_id: REVIEW.into(),
            target_kind: "plan".into(),
            author_handoff: None,
        }),
        ..Default::default()
    };
    let invocation = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap();
    assert_eq!(
        invocation.readonly_files,
        [
            invocation.scratch.join("review-feedback.json"),
            invocation.scratch.join("agent-review-feedback.json"),
        ]
    );
    assert_read_only(&invocation.readonly_files[0], &content);
    assert_read_only(&invocation.readonly_files[1], &verdict);
    let prompt = String::from_utf8(invocation.stdin).unwrap();
    assert!(prompt.contains("bug-17"));
    assert!(prompt.contains("Preserve all checks."));
    assert!(prompt.contains("Read the complete reviewer verdict"));
    assert!(f.process.recorded_spawns().is_empty());
}

fn antigravity(f: &mut Fixture) {
    f.config.profiles[0].backend = "antigravity".into();
    f.config.binaries.retain(|(name, _)| name != "codex");
    f.config
        .binaries
        .push(("antigravity".into(), f.binary.clone()));
    f.config = crate::worker::config::validated_copy(&f.config).unwrap();
    f.lease.recipe["backend"] = json!("antigravity");
}

fn antigravity_complete(conversation: &str, response: &str) -> Vec<u8> {
    [
        json!({"event": "init", "conversation_id": conversation}),
        json!({
            "event": "result",
            "result": {
                "conversation_id": conversation,
                "status": "SUCCESS",
                "response": response,
                "usage": {"input_tokens": 13, "output_tokens": 4}
            }
        }),
    ]
    .iter()
    .map(|record| format!("{record}\n"))
    .collect::<String>()
    .into_bytes()
}

#[test]
fn antigravity_plan_stages_restricted_settings_and_the_defect_request() {
    let mut f = Fixture::new();
    antigravity(&mut f);
    f.lease.task_kind = "defect".into();
    f.lease.defect = Some(json!({"symptom":"Application failed to start"}));
    let mut runner = f.runner(true, false);
    runner.prepare().unwrap();
    let invocation = runner
        .invocation(
            &f.lease,
            &f.workspace,
            false,
            &InvocationContexts::default(),
        )
        .unwrap();
    assert_eq!(invocation.backend, "antigravity");
    assert!(invocation
        .argv
        .windows(2)
        .any(|pair| pair == ["--mode", "plan"]));
    assert!(invocation
        .argv
        .windows(2)
        .any(|pair| pair == ["--settings", "/run/forge-coding-attempt/settings.json"]));
    let settings_path = invocation.scratch.join("settings.json");
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    assert_eq!(settings["useG1Credits"], false);
    assert_eq!(
        settings["permissions"]["deny"],
        json!(["mcp(*)", "execute_url(*)", "write_file(*)"])
    );
    assert_eq!(
        settings_path.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let payload: serde_json::Value = serde_json::from_slice(&invocation.stdin).unwrap();
    assert_eq!(payload["event"], "user");
    let prompt = payload["message"]["content"].as_str().unwrap();
    assert!(prompt.contains("Application failed to start"));
    assert!(prompt.contains(DEFECT_TRIAGE));
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn antigravity_retryable_plan_propagates_and_remembers_the_bound_conversation() {
    let mut f = Fixture::new();
    antigravity(&mut f);
    f.lease.resume_attempt_id = Some("99999999-9999-4999-8999-999999999999".into());
    f.lease.resume_workspace_digest = Some("b".repeat(64));
    let mut runner = f.runner_with_sessions(true, Some(f.sessions(false)), None);
    RunnerPort::prepare(&mut runner).unwrap();
    f.emit(
        StreamKind::Stdout,
        antigravity_complete(WARM, "observable antigravity plan"),
        0,
    );
    let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
    assert_eq!(outcome.status, "awaiting_review");
    assert_eq!(outcome.text, "observable antigravity plan");
    assert_eq!(outcome.conversation_id.as_deref(), Some(WARM));
    assert_eq!(
        outcome.usage,
        Some(json!({"input_tokens": 13, "output_tokens": 4}))
    );
    assert!(outcome.stop_proof.scope_stopped);
    assert!(!outcome.fresh_session);
    let scratch = f.config.state_root.join("attempts").join(ATTEMPT);
    assert!(scratch.join("settings.json").is_file());
    let calls = f.calls.borrow();
    assert_eq!(
        calls.sessions,
        ["prepare", "select", "invalidate", "remember"]
    );
    assert_eq!(calls.remembered, [WARM]);
    assert_eq!(calls.stops, [f.lease.unit_name.as_str()]);
    assert_eq!(calls.launches.len(), 1);
    assert!(calls.launches[0]
        .windows(2)
        .any(|pair| pair == ["--mode", "plan"]));
    assert!(calls.launches[0]
        .windows(2)
        .any(|pair| pair == ["--conversation", WARM]));
    let spawns = f.process.recorded_spawns();
    assert_eq!(spawns.len(), 1);
    assert_eq!(spawns[0].argv, calls.launches[0]);
    assert!(spawns[0].piped_stdin);
}

#[test]
fn antigravity_independent_review_skips_continuation_lookup() {
    let mut f = Fixture::new();
    antigravity(&mut f);
    reviewer(&mut f);
    f.lease.workflow_id = Some(WORKFLOW.into());
    f.lease.workflow_review_id = Some(REVIEW.into());
    let content = b"{\"version\":1,\"summary\":\"Bound Antigravity review\"}".to_vec();
    let digest = sha256_hex(&content);
    f.lease.review_target_sha256 = Some(digest.clone());
    let contexts = InvocationContexts {
        peer: Some(PeerReviewContext {
            content: content.clone(),
            sha256: digest.clone(),
            workflow_id: WORKFLOW.into(),
            workflow_review_id: REVIEW.into(),
            target_kind: "plan".into(),
        }),
        ..Default::default()
    };
    let mut runner = f.runner_with_sessions(true, Some(f.sessions(false)), None);
    RunnerPort::prepare(&mut runner).unwrap();
    let invocation = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap();
    assert_eq!(invocation.backend, "antigravity");
    assert!(invocation.session.is_none());
    assert!(!invocation.argv.iter().any(|arg| arg == "--conversation"));
    let scratch = f.config.state_root.join("attempts").join(ATTEMPT);
    assert_eq!(
        invocation.readonly_files,
        [scratch.join("agent-review.json")]
    );
    assert_read_only(&invocation.readonly_files[0], &content);
    assert!(scratch.join("settings.json").is_file());
    let payload: serde_json::Value = serde_json::from_slice(&invocation.stdin).unwrap();
    let prompt = payload["message"]["content"].as_str().unwrap();
    assert!(prompt.contains("/run/forge-coding-attempt/agent-review.json"));
    assert!(prompt.contains(&digest));
    assert_eq!(f.calls.borrow().sessions, ["prepare"]);
    assert!(f.calls.borrow().launches.is_empty());
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn antigravity_session_selection_failure_needs_reconcile_before_staging_or_spawning() {
    let mut f = Fixture::new();
    antigravity(&mut f);
    let mut runner = f.runner_with_sessions(true, Some(f.sessions(true)), None);
    RunnerPort::prepare(&mut runner).unwrap();
    let err = RunnerPort::run(
        &mut runner,
        &f.lease,
        &f.workspace,
        RunCallbacks::default(),
        &StopFlag::new(),
        &InvocationContexts::default(),
    )
    .unwrap_err();
    assert_eq!(error_outcome(&err).0, "needs_reconcile");
    assert_eq!(
        error_outcome(&err).1,
        "Antigravity continuation metadata is unavailable; review is required."
    );
    let scratch = f.config.state_root.join("attempts").join(ATTEMPT);
    assert!(!scratch.exists());
    assert!(!scratch.join("settings.json").exists());
    let calls = f.calls.borrow();
    assert_eq!(calls.sessions, ["prepare", "select"]);
    assert!(calls.remembered.is_empty());
    assert!(calls.launches.is_empty());
    assert!(calls.stops.is_empty());
    assert!(f.process.recorded_spawns().is_empty());
}
