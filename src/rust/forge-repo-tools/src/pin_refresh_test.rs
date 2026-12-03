use super::*;

fn sha(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn digest(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn valid_input() -> PinRefreshInput {
    PinRefreshInput {
        task_base_revision: sha('a'),
        main_tip: MainTipSource::Explicit { sha: sha('b') },
        candidate: "feature/agy".into(),
        workflow_policy_digest: digest('2'),
        recipe_policy_digest: digest('1'),
        generation_count: 0,
        actor: PinRefreshActor::new("operator", "leonardo"),
        gates: vec![GateSpec::new(
            "repo-tests",
            "cargo",
            vec!["test".into(), "-p".into(), "forge-repo-tools".into()],
        )],
    }
}

#[test]
fn pure_validation_rejects_bad_shas_refs_actor_and_gates() {
    let mut bad_sha = valid_input();
    bad_sha.task_base_revision = "not-a-sha".into();
    assert!(matches!(
        bad_sha.validate_syntax(),
        Err(RepoToolError::Config(_))
    ));

    let mut bad_ref = valid_input();
    bad_ref.candidate = "--evil".into();
    assert!(matches!(
        bad_ref.validate_syntax(),
        Err(RepoToolError::Config(_))
    ));

    let mut bad_actor = valid_input();
    bad_actor.actor.id = "  ".into();
    assert!(matches!(
        bad_actor.validate_syntax(),
        Err(RepoToolError::Config(_))
    ));

    let mut bad_gate = valid_input();
    bad_gate.gates[0].program = "".into();
    assert!(matches!(
        bad_gate.validate_syntax(),
        Err(RepoToolError::Config(_))
    ));
}

#[test]
fn pure_refusals_catch_generation_limit_and_empty_gates() {
    let mut gen1 = valid_input();
    gen1.generation_count = 1;
    assert_eq!(
        gen1.check_pure_refusals().map(|(r, _)| r),
        Some(PinRefreshRefusal::GenerationLimitExceeded)
    );
    assert!(matches!(gen1.validate(), Err(RepoToolError::Violation(_))));

    let mut no_gates = valid_input();
    no_gates.gates.clear();
    assert_eq!(
        no_gates.check_pure_refusals().map(|(r, _)| r),
        Some(PinRefreshRefusal::GatesRequired)
    );
    assert!(matches!(
        no_gates.validate(),
        Err(RepoToolError::Violation(_))
    ));
}

#[test]
fn audit_record_json_round_trip_matches_exact_contract() {
    let record = PinRefreshAuditRecord {
        schema_version: 1,
        event_kind: "checkpoint".into(),
        stage: "pin_refreshed".into(),
        actor: PinRefreshActor::new("operator", "leonardo"),
        old_base: sha('a'),
        new_base: sha('b'),
        old_policy_digest: digest('1'),
        new_policy_digest: digest('2'),
        generation_count: 1,
        candidate: CandidateAudit {
            ref_name: "feature/task-42".into(),
            old_commit: sha('c'),
            new_commit: sha('d'),
            expected_tree: sha('e'),
            actual_tree: sha('e'),
            content_preserved: true,
        },
        gate_evidence: vec![GateEvidence {
            name: "workspace-tests".into(),
            program: "cargo".into(),
            args: vec!["test".into()],
            exit_code: 0,
            passed: true,
        }],
    };

    let val = serde_json::to_value(&record).unwrap();
    assert_eq!(val["schema_version"], 1);
    assert_eq!(val["event_kind"], "checkpoint");
    assert_eq!(val["stage"], "pin_refreshed");
    assert_eq!(val["actor"]["kind"], "operator");
    assert_eq!(val["actor"]["id"], "leonardo");
    assert_eq!(val["old_base"], sha('a'));
    assert_eq!(val["new_base"], sha('b'));
    assert_eq!(val["old_policy_digest"], digest('1'));
    assert_eq!(val["new_policy_digest"], digest('2'));
    assert_eq!(val["generation_count"], 1);
    assert_eq!(val["candidate"]["ref"], "feature/task-42");
    assert_eq!(val["candidate"]["old_commit"], sha('c'));
    assert_eq!(val["candidate"]["new_commit"], sha('d'));
    assert_eq!(val["candidate"]["expected_tree"], sha('e'));
    assert_eq!(val["candidate"]["actual_tree"], sha('e'));
    assert_eq!(val["candidate"]["content_preserved"], true);
    assert_eq!(val["gate_evidence"][0]["exit_code"], 0);
    assert_eq!(val["gate_evidence"][0]["passed"], true);

    let round_trip: PinRefreshAuditRecord = serde_json::from_value(val).unwrap();
    assert_eq!(round_trip, record);
}

#[test]
fn report_exit_codes_match_addendum() {
    let refused = PinRefreshReport::refused(
        PinRefreshRefusal::GatesRequired,
        "gates required",
        Vec::new(),
    );
    assert_eq!(refused.exit_code(), 2);
    let val = serde_json::to_value(&refused).unwrap();
    assert_eq!(val["status"], "refused");
    assert_eq!(val["refusal"], "gates-required");

    let rebase_failed = PinRefreshReport::refused_with_error(
        PinRefreshRefusal::RebaseFailed,
        "isolated worktree rebase failed to run (exit 128); candidate ref untouched",
        "git rebase exited with 128: fatal: empty ident name not allowed",
        Vec::new(),
    );
    assert_eq!(rebase_failed.exit_code(), 2);
    let rf_val = serde_json::to_value(&rebase_failed).unwrap();
    assert_eq!(rf_val["status"], "refused");
    assert_eq!(rf_val["refusal"], "rebase-failed");
    assert!(rf_val.get("audit_record").is_none());
    assert_eq!(
        rf_val["underlying_error"],
        "git rebase exited with 128: fatal: empty ident name not allowed"
    );
    let round_trip: PinRefreshReport = serde_json::from_value(rf_val).unwrap();
    assert_eq!(round_trip, rebase_failed);
}
