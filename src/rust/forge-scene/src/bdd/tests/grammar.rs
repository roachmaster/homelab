use crate::bdd::parse;

#[test]
fn steps_parse_into_capability_state_and_behavior_nodes() {
    let feature = parse(
        "Feature: Crates\n  Dogs and crates.\n\n  Scenario: Trained\n    Given a dog can be crate trained\n    When it is crate trained\n    Then it is calm in a crate\n    And it sleeps\n",
    )
    .unwrap();
    assert_eq!(feature.narrative, ["Dogs and crates."]);
    let scenario = &feature.scenarios[0];
    assert_eq!(
        scenario.capabilities[0].0.text,
        "a dog can be crate trained"
    );
    assert_eq!(scenario.states[0].0.line, 6);
    assert_eq!(scenario.behaviors.len(), 2);
}

#[test]
fn out_of_order_and_incomplete_scenarios_are_rejected() {
    let backwards =
        "Feature: x\nScenario: y\nGiven a dog can bark\nThen it barks\nWhen it is awake\n";
    assert_eq!(parse(backwards).unwrap_err().line, 5);
    let no_then = "Feature: x\nScenario: y\nGiven a dog can bark\nWhen it is awake\n";
    assert!(parse(no_then).is_err());
    assert!(parse("Scenario: y\n").is_err());
}
