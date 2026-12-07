use super::super::*;

fn valid_policy() -> WorkWorkflowPolicy {
    WorkWorkflowPolicy {
        policy_digest: "c".repeat(64),
        policy_id: None,
        policy_generation: None,
        author_profile: "agy-primary".into(),
        reviewer_profile: "codex-primary".into(),
        max_plan_revisions: 3,
        max_code_revisions: 10,
        auto_merge: true,
    }
}

fn valid_summary() -> WorkWorkflowSummary {
    WorkWorkflowSummary {
        retry_event: None,
        kind: WorkWorkflowKind::Native,
        workflow_id: "11111111-1111-4111-8111-111111111111".into(),
        policy_digest: "c".repeat(64),
        phase: WorkWorkflowPhase::Plan,
        author_profile: "agy-primary".into(),
        reviewer_profile: "codex-primary".into(),
        plan_revisions: 0,
        max_plan_revisions: 3,
        code_revisions: 0,
        max_code_revisions: 10,
        escalation_reason: None,
        can_cancel: true,
        reviewer_task_id: None,
        candidate_commit: None,
        merge_commit: None,
    }
}

#[test]
fn policy_identity_is_optional_but_paired_and_well_formed() {
    let mut policy = valid_policy();
    policy.policy_id = Some("11111111-1111-4111-8111-111111111111".into());
    policy.policy_generation = Some(1);
    assert!(policy.is_valid());
    let decoded: WorkWorkflowPolicy =
        serde_json::from_value(serde_json::to_value(&policy).unwrap()).unwrap();
    assert_eq!(decoded, policy);
    let mut unpaired = policy.clone();
    unpaired.policy_generation = None;
    assert!(!unpaired.is_valid());
    let mut zero = policy.clone();
    zero.policy_generation = Some(0);
    assert!(!zero.is_valid());
    let mut malformed = policy;
    malformed.policy_id = Some("not-a-uuid".into());
    assert!(!malformed.is_valid());
    let legacy: WorkWorkflowPolicy = serde_json::from_value(serde_json::json!({
        "policy_digest": "c".repeat(64), "author_profile": "agy-primary",
        "reviewer_profile": "codex-primary", "max_plan_revisions": 3,
        "max_code_revisions": 10, "auto_merge": true
    }))
    .unwrap();
    assert_eq!(legacy, valid_policy());
}

#[test]
fn policy_validates_exact_boundaries() {
    assert!(valid_policy().is_valid());
    let mut policy = valid_policy();
    policy.policy_digest = "c".repeat(63);
    assert!(!policy.is_valid());
    let mut policy = valid_policy();
    policy.policy_digest = "C".repeat(64);
    assert!(!policy.is_valid());
    let mut policy = valid_policy();
    policy.author_profile.clear();
    assert!(!policy.is_valid());
    let mut policy = valid_policy();
    policy.reviewer_profile = policy.author_profile.clone();
    assert!(!policy.is_valid());
    let mut policy = valid_policy();
    policy.max_plan_revisions = MAX_AGENT_RETRIES + 1;
    assert!(!policy.is_valid());
    let mut policy = valid_policy();
    policy.max_code_revisions = MAX_AGENT_RETRIES + 1;
    assert!(!policy.is_valid());
}

#[test]
fn phase_labels_and_processing_are_exact() {
    let cases = [
        (WorkWorkflowPhase::Plan, "Authoring plan", true),
        (WorkWorkflowPhase::PlanReview, "Reviewing plan", true),
        (WorkWorkflowPhase::PlanRevision, "Revising plan", true),
        (WorkWorkflowPhase::Implement, "Implementing", true),
        (WorkWorkflowPhase::Checks, "Running checks", true),
        (WorkWorkflowPhase::CodeReview, "Reviewing code", true),
        (WorkWorkflowPhase::Repair, "Repairing", true),
        (WorkWorkflowPhase::Publishing, "Publishing", true),
        (WorkWorkflowPhase::Hosted, "Hosted checks pending", true),
        (WorkWorkflowPhase::Merging, "Merging", true),
        (WorkWorkflowPhase::Completed, "Merged", false),
        (WorkWorkflowPhase::Cancelled, "Cancelled", false),
        (WorkWorkflowPhase::Escalated, "Needs attention", false),
    ];
    assert_eq!(cases.len(), 13);
    for (phase, label, processing) in cases {
        assert_eq!(phase.label(), label);
        assert_eq!(phase.is_processing(), processing);
    }
}

#[test]
fn summary_validates_exact_rules() {
    assert!(valid_summary().is_valid());
    let mut summary = valid_summary();
    summary.workflow_id = "not-a-uuid".into();
    assert!(!summary.is_valid());
    let mut summary = valid_summary();
    summary.candidate_commit = Some("a".repeat(39));
    assert!(!summary.is_valid());
    let mut summary = valid_summary();
    summary.merge_commit = Some("g".repeat(40));
    assert!(!summary.is_valid());
    let mut summary = valid_summary();
    summary.plan_revisions = 40;
    assert!(summary.is_valid());
    let mut summary = valid_summary();
    summary.code_revisions = 60;
    assert!(summary.is_valid());
    let mut summary = valid_summary();
    summary.reviewer_profile = summary.author_profile.clone();
    assert!(!summary.is_valid());
    let mut summary = valid_summary();
    summary.phase = WorkWorkflowPhase::Completed;
    assert!(!summary.is_valid());
    summary.can_cancel = false;
    assert!(summary.is_valid());
    let mut summary = valid_summary();
    summary.escalation_reason = Some("x".repeat(2049));
    assert!(!summary.is_valid());
    let mut summary = valid_summary();
    summary.escalation_reason = Some("x".repeat(2048));
    assert!(summary.is_valid());
}

#[test]
fn shared_retry_limit_accepts_twenty_and_preserves_spent_revisions() {
    let mut policy = valid_policy();
    policy.max_plan_revisions = MAX_AGENT_RETRIES;
    policy.max_code_revisions = MAX_AGENT_RETRIES;
    assert!(policy.is_valid());
    let mut summary = valid_summary();
    summary.max_plan_revisions = MAX_AGENT_RETRIES;
    summary.max_code_revisions = MAX_AGENT_RETRIES;
    summary.plan_revisions = 4;
    summary.code_revisions = MAX_AGENT_RETRIES;
    assert!(summary.is_valid());
    summary.plan_revisions = MAX_AGENT_RETRIES;
    assert!(summary.is_valid());
    summary.plan_revisions += 1;
    assert!(summary.is_valid());
    summary.plan_revisions = 3;
    summary.max_plan_revisions = 3;
    summary.code_revisions = 0;
    summary.max_code_revisions = 3;
    assert!(summary.is_valid());
}
