use crate::bdd::{ensure, verify, verify_scenarios, Steps};

const FEATURE: &str = "Feature: A scoped test\nScenario: First\n Given a worker can run\n Then the count increases\nScenario: Second\n Given a worker can wait\n Then the count stays unchanged";

#[test]
fn requires_unique_existing_names_and_preserves_unbound_failures_in_full_runs() {
    let steps = Steps::<usize>::new()
        .given("a worker can run", |w, _| {
            *w += 1;
            Ok(())
        })
        .then("the count increases", |w, _| {
            ensure(*w == 1, "worker did not run")
        });
    let subset = verify_scenarios(FEATURE, &steps, &["First"]).unwrap();
    assert_eq!((subset.scenarios, subset.steps), (1, 2));
    assert!(verify(FEATURE, &steps).is_err());
    for invalid in [
        vec![],
        vec!["missing"],
        vec!["First", "First"],
        vec!["Second"],
    ] {
        assert!(verify_scenarios(FEATURE, &steps, &invalid).is_err());
    }
    assert!(verify_scenarios(&FEATURE.replace("Second", "First"), &steps, &["First"]).is_err());
}
