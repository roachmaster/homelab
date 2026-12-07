use forge_core::bootstrap::{RegistrationError, ValidationError};

use crate::{EnvBuilder, FoundationError};

#[test]
fn a_complete_plan_freezes_in_dependency_order() {
    let frozen = EnvBuilder::new("prod")
        .stage("collar", &[])
        .unwrap()
        .stage("dog", &["collar"])
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(frozen.name(), "prod");
    assert_eq!(frozen.bindings().collect::<Vec<_>>(), ["collar", "dog"]);
}

#[test]
fn a_missing_requirement_fails_at_freeze() {
    let error = EnvBuilder::new("lonely")
        .stage("kennel", &["dog"])
        .unwrap()
        .freeze()
        .unwrap_err();
    assert_eq!(error.missing_binding(), Some("dog"));
    assert!(matches!(
        error,
        FoundationError::Freeze(ValidationError::MissingRequirement { .. })
    ));
}

#[test]
fn a_port_cannot_be_bound_twice() {
    let error = EnvBuilder::new("prod")
        .stage("dog", &[])
        .unwrap()
        .stage("dog", &[])
        .err()
        .unwrap();
    assert!(matches!(
        error,
        FoundationError::Registration(RegistrationError::DuplicateGroup(_))
    ));
}
