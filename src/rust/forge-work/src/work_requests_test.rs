use super::*;

#[test]
fn test_plan_decision_round_trip() {
    assert_eq!(PlanDecision::Resume.as_str(), "resume");
    assert_eq!(PlanDecision::Revise.as_str(), "revise");
    assert_eq!(PlanDecision::Cancel.as_str(), "cancel");

    assert_eq!(PlanDecision::parse("resume"), Some(PlanDecision::Resume));
    assert_eq!(PlanDecision::parse("revise"), Some(PlanDecision::Revise));
    assert_eq!(PlanDecision::parse("cancel"), Some(PlanDecision::Cancel));
    assert_eq!(PlanDecision::parse("approve"), None);
}
