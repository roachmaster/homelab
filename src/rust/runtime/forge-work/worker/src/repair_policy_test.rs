use super::*;

#[test]
fn fingerprint_matches_the_python_value() {
    // Pinned against work_repair_policy.failure_fingerprint.
    let expected = "e96fc7bfd8bd744d51bf39ecced86fe4d1be4f4ac17caf95097a4b92c03be920";
    let raw = failure_fingerprint(
        "Make-CI ",
        "E501",
        "./src//main.rs",
        "Failed at 2026-11-27T10:00:00Z pid 1234 abcdef0123456789abcdef0123456789abcdef01",
    )
    .unwrap();
    assert_eq!(raw, expected);
    let normalized = failure_fingerprint(
        "make-ci",
        "e501",
        "src/main.rs",
        "failed at <timestamp> pid=<pid> <sha>",
    )
    .unwrap();
    assert_eq!(normalized, expected);
}

#[test]
fn precedence_matrix() {
    let policy = RepairPolicy::default();
    let mut obs = RepairObservation::simple("source").unwrap();
    // Cleanup gate beats cancellation.
    obs.cleanup_confirmed = false;
    obs.cancelled = true;
    assert_eq!(decide_repair(&obs, &policy).disposition, "needs_reconcile");
    obs.cleanup_confirmed = true;
    assert_eq!(decide_repair(&obs, &policy).disposition, "cancelled");
    obs.cancelled = false;
    // A pass never auto-accepts.
    obs.category = "pass".into();
    obs.checks_passed = true;
    let decision = decide_repair(&obs, &policy);
    assert_eq!(decision.disposition, "awaiting_review");
    obs.checks_passed = false;
    assert_eq!(decide_repair(&obs, &policy).reason, "checks_not_passed");
    // Infrastructure retries do not consume a round.
    obs.category = "infrastructure".into();
    obs.infrastructure_retries = 3;
    let decision = decide_repair(&obs, &policy);
    assert_eq!(decision.disposition, "retry_infrastructure");
    assert!(!decision.consume_round);
    obs.infrastructure_retries = 20;
    assert_eq!(
        decide_repair(&obs, &policy).reason,
        "infrastructure_retries_exhausted"
    );
    // Source repair consumes a round until limits bite.
    obs.category = "source".into();
    obs.infrastructure_retries = 0;
    let decision = decide_repair(&obs, &policy);
    assert_eq!(decision.disposition, "repair");
    assert!(decision.consume_round);
    obs.verified_progress = false;
    obs.stagnant_rounds = 20;
    assert_eq!(decide_repair(&obs, &policy).reason, "no_progress");
    obs.verified_progress = true;
    assert_eq!(decide_repair(&obs, &policy).disposition, "repair");
    obs.repair_round = 20;
    assert_eq!(decide_repair(&obs, &policy).reason, "max_rounds_exhausted");
}

#[test]
fn policy_and_observation_validation() {
    assert!(RepairPolicy::new(0, 0, 0).is_err());
    assert!(RepairPolicy::new(21, 1, 0).is_err());
    assert!(RepairPolicy::new(20, 1, 20).is_ok());
    assert!(RepairObservation::simple("bogus").is_err());
    assert!(failure_fingerprint("", "x", "", "").is_err());
}
