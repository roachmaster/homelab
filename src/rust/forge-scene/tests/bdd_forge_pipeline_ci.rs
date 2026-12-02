//! Red acceptance cases for the native CI gate policy. The tests construct the
//! real gate contract without running its commands or touching host services.

use forge_jenkins::native_policy::NATIVE_PROFILE;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work_publication::ci_contract::{CiGateContractFactory, CiGatePlan};

const FEATURE: &str = include_str!("../features/forge_pipeline_ci_execution.feature");

#[derive(Default)]
struct World {
    scope: Option<&'static str>,
    plan: Option<CiGatePlan>,
}

impl World {
    fn plan_gate(&mut self) -> Result<(), String> {
        let scope = self.scope.ok_or("verification scope was not selected")?;
        self.plan = Some(
            CiGateContractFactory::new(NATIVE_PROFILE)?
                .create()
                .plan(scope)?,
        );
        Ok(())
    }

    fn plan(&self) -> Result<&CiGatePlan, String> {
        self.plan
            .as_ref()
            .ok_or_else(|| "no native gate plan".into())
    }
}

#[test]
fn native_ci_gate_contract() {
    let steps = Steps::<World>::new()
        .given("Forge can plan verification for an assigned feature branch", |world, _| {
            world.scope = Some("branch/codex");
            Ok(())
        })
        .given("Forge can plan verification for main", |world, _| {
            world.scope = Some("main");
            Ok(())
        })
        .when("Forge constructs the native branch gate plan", |world, _| world.plan_gate())
        .when("Forge constructs the native main gate plan", |world, _| world.plan_gate())
        .when("Forge constructs the native main gate plan without a declared root change", |world, _| {
            world.plan_gate()
        })
        .then("the gate requires a coverage stage with an exclusive threshold of 85 percent", |world, _| {
            let plan = world.plan()?;
            ensure(
                plan.phases.iter().any(|phase| phase.kind == "coverage"),
                "native branch plan has no executable coverage stage",
            )?;
            ensure(
                plan.coverage().and_then(|coverage| {
                    coverage["line_coverage"]["minimum_exclusive_percent"].as_u64()
                }) == Some(85),
                "native branch plan does not enforce strictly greater than 85 percent line coverage",
            )
        })
        .then("the gate requires Playwright, QA harness, and PostgreSQL verification", |world, _| {
            let plan = world.plan()?;
            for required in ["browser-journeys", "browser-driver-tests", "backend-main"] {
                ensure(
                    plan.phases.iter().any(|phase| phase.phase_id == required),
                    format!("native main plan is missing its existing {required} stage"),
                )?;
            }
            Ok(())
        })
        .then("the gate requires a K3s candidate smoke stage", |world, _| {
            ensure(
                world.plan()?.phases.iter().any(|phase| phase.logical_gate == "k3s-smoke"),
                "native main plan has no required K3s candidate smoke stage",
            )
        })
        .then("compilation awaits an affected-crate selection and no unconditional workspace compilation is scheduled", |world, _| {
            let plan = world.plan()?;
            let unscoped: Vec<_> = plan.phases.iter()
                .filter(|phase| phase.kind == "compilation" && phase.argv.iter().any(|arg| arg == "PACKAGE="))
                .map(|phase| phase.phase_id.as_str())
                .collect();
            ensure(
                unscoped.is_empty(),
                format!("native main plan still unconditionally schedules workspace compilation: {unscoped:?}"),
            )?;
            let selection = plan.phases.iter().position(|phase| phase.phase_id == "affected-crate-plan");
            let compilation = plan.phases.iter().position(|phase| phase.kind == "compilation");
            ensure(
                matches!((selection, compilation), (Some(selection), Some(compilation)) if selection < compilation),
                "native main plan must select affected crates before compiling",
            )
        });

    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 3);
}
