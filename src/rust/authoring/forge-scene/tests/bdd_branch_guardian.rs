use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::branch_guardian::*;

#[path = "../../../runtime/forge-work/src/branch_guardian/turn_fixture.rs"]
mod turn_fixture;

#[derive(Default)]
struct World {
    decision: Option<Decision>,
}

#[test]
fn branch_guardian_lifecycle() {
    let steps = Steps::<World>::new()
        .given(
            "the main guardian can verify a published feature candidate",
            |_, _| Ok(()),
        )
        .when("the candidate passes Order 2", |world, _| {
            world.decision = Some(turn_fixture::evaluate_publication(true));
            Ok(())
        })
        .when("the candidate fails Order 2", |world, _| {
            world.decision = Some(turn_fixture::evaluate_publication(false));
            Ok(())
        })
        .then(
            "the guardian promotes the verified revision and wakes workspaces",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected promotion",
                )
            },
        )
        .then(
            "the guardian restores the healthy tree and files a defect",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Quarantined { .. })),
                    "expected quarantine",
                )
            },
        );
    let report = verify(include_str!("../features/branch_guardian.feature"), &steps).unwrap();
    assert_eq!(report.scenarios, 2);
}
