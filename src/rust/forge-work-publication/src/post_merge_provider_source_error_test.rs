use super::*;
#[test]
fn source_preparation_keeps_typed_rejection_across_the_normal_provider_boundary() {
    let source = crate::trusted_delivery::SourceArtifactRejected::new(
        &"a".repeat(40),
        &"b".repeat(40),
        &"b".repeat(40),
        vec![(
            "cache/fixture.pyc".into(),
            "private_or_generated_artifact".into(),
        )],
        1,
    )
    .unwrap();
    match provider_error(DeliveryError::Artifacts(Box::new(source.clone()))) {
        ProviderError::SourceArtifacts(actual) => assert_eq!(*actual, source),
        _ => panic!("source rejection must not become a transient text error"),
    }
}
