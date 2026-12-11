use forge_scene::bdd::{ensure, verify, Steps};

use forge_work::branch_guardian::*;

#[path = "../../../runtime/forge-work/src/branch_guardian/turn_fixture.rs"]
mod turn_fixture;

#[path = "../../../runtime/forge-work/src/branch_guardian/tier_fixture.rs"]
mod tier_fixture;

#[derive(Default)]
struct World {
    decision: Option<Decision>,
}

#[test]
fn branch_guardian_slice5_lifecycle() {
    let steps = Steps::<World>::new()
        .given(
            "the rc guardian can verify a promoted main candidate",
            |_, _| Ok(()),
        )
        .given(
            "the main guardian can excise a culprit commit named by an excise notice",
            |_, _| Ok(()),
        )
        .given(
            "the release promoter can verify a qualifying receipt for an rc candidate",
            |_, _| Ok(()),
        )
        .when("the candidate passes Order 3", |world, _| {
            world.decision = Some(tier_fixture::evaluate_rc(true));
            Ok(())
        })
        .when("the candidate fails Order 3", |world, _| {
            world.decision = Some(tier_fixture::evaluate_rc(false));
            Ok(())
        })
        .when("the culprit is still the main tip", |world, _| {
            world.decision = Some(tier_fixture::evaluate_excise_tip());
            Ok(())
        })
        .when("the receipt matches the staged candidate", |world, _| {
            let qualified = QualifyingReceipt {
                turn_id: uuid::Uuid::from_u128(7),
                candidate: Revision {
                    oid: "c".repeat(40),
                    tree: "2".repeat(40),
                },
            };
            world.decision = Some(tier_fixture::evaluate_release(Some(qualified)));
            Ok(())
        })
        .when("no qualifying receipt exists", |world, _| {
            world.decision = Some(tier_fixture::evaluate_release(None));
            Ok(())
        })
        .then(
            "the guardian advances rc to the verified revision",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected rc promotion",
                )
            },
        )
        .then(
            "the guardian resets rc to its healthy anchor and files a defect and an excise notice",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Quarantined { .. })),
                    "expected rc quarantine",
                )
            },
        )
        .then(
            "the guardian restores the rc healthy tree and wakes workspaces",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Excised { .. })),
                    "expected excision",
                )
            },
        )
        .then(
            "the promoter advances release and emits the ready event",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected release promotion",
                )
            },
        )
        .then("the promoter refuses the promotion", |world, _| {
            ensure(
                matches!(world.decision, Some(Decision::Refused { .. })),
                "expected refusal",
            )
        });
    let report = verify(
        include_str!("../features/branch_guardian_slice5.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 5);
}
