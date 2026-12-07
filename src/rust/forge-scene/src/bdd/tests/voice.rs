use crate::bdd::{check_voice, parse, VoiceError};

fn voice(steps: &str) -> Vec<VoiceError> {
    check_voice(&parse(&format!("Feature: f\nScenario: s\n{steps}")).unwrap())
}

#[test]
fn observable_behaviour_passes() {
    assert!(voice(
        "Given a dog can be crate trained\nWhen it is crate trained\nThen it is calm in a crate\n"
    )
    .is_empty());
}

#[test]
fn restating_the_state_fails() {
    let errors = voice(
        "Given a dog can be crate trained\nWhen it is crate trained\nThen it is crate trained\n",
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].line, 5);
}

#[test]
fn routing_language_fails() {
    assert_eq!(
        voice(
            "Given a dog can have an owner\nWhen it is owned\nThen it answers through its owner\n"
        )
        .len(),
        1
    );
}

#[test]
fn a_given_without_a_capability_fails() {
    assert_eq!(voice("Given a dog\nThen it barks\n").len(), 1);
}
