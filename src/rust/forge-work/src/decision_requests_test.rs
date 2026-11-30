use super::*;

#[test]
fn review_decision_round_trip() {
    for (decision, text) in [
        (ReviewDecision::Approve, "approve"),
        (ReviewDecision::Repair, "repair"),
        (ReviewDecision::Escalate, "escalate"),
        (ReviewDecision::RetryInfrastructure, "retry_infrastructure"),
        (ReviewDecision::Cancel, "cancel"),
    ] {
        assert_eq!(decision.as_str(), text);
        assert_eq!(ReviewDecision::parse(text), Some(decision));
    }
    assert_eq!(ReviewDecision::parse("resume"), None);
}

#[test]
fn handoff_authority_matches_only_its_value() {
    let authority = HandoffAuthority::new("host-secret");
    assert!(authority.matches("host-secret"));
    assert!(!authority.matches("other"));
}
