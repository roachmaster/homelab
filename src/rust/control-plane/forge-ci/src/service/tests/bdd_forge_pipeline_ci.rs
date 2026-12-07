//! Acceptance cases for the gate plan exposed by the Forge CI microservice.

use forge_ci::service::boot::register;
use forge_ci::service::bridge::{
    build_bridge, CiServicePayload, CiServiceResponse, PipelinePlanArgs, VerifiedCallerContext,
    CONTRACT_VERSION, ROUTE_PIPELINE_PLAN,
};
use forge_ci::service::config::{ServiceConfig, ServiceMode};
use forge_ci_common::pipeline_policy::{
    AffectedMainBuild, PipelineGate, PipelinePlan, PipelineScope, PIPELINE_PROFILE,
};
use forge_clients::boot::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::Registry;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::Factory;
use forge_scene::bdd::{ensure, verify, Steps};
use std::sync::Arc;

const FEATURE: &str = include_str!(
    "../../../../../authoring/forge-scene/features/forge_pipeline_ci_execution.feature"
);

#[derive(Default)]
struct World {
    scope: Option<PipelineScope>,
    plan: Option<PipelinePlan>,
}

impl World {
    fn plan_gate(&mut self) -> Result<(), String> {
        let scope = self.scope.ok_or("verification scope was not selected")?;
        let clients = FacadeConfig::empty();
        let mut config =
            ServiceConfig::default_for_state_dir("/pipeline-bdd", "test-token-ci-pipeline");
        config.bind_addr.set_port(0);
        config.mode = ServiceMode::Planning;
        config.check_command.clear();
        let registry = Registry::new()
            .register(register_clients(clients).map_err(|e| e.to_string())?)
            .map_err(|e| e.reason().to_string())?
            .register(register(config).map_err(|e| e.to_string())?)
            .map_err(|e| e.reason().to_string())?
            .freeze()
            .map_err(|e| e.reason().to_string())?;
        let (((), clients), service) = registry.into_factories();
        let runtime = service
            .bind(clients.create().map_err(|e| e.to_string())?)
            .create()
            .map_err(|e| e.to_string())?;
        let bridge = build_bridge(Arc::clone(runtime.engine())).map_err(|e| e.to_string())?;
        let route =
            RouteKey::new(ROUTE_PIPELINE_PLAN, CONTRACT_VERSION).map_err(|e| e.to_string())?;
        let header = Header::new(route, "bdd-plan").map_err(|e| e.to_string())?;
        let response = bridge
            .dispatch(
                Envelope::new(
                    header,
                    CiServicePayload::PipelinePlan(PipelinePlanArgs { scope }),
                ),
                &VerifiedCallerContext::authenticated(),
            )
            .map_err(|e| e.to_string())?;
        let CiServiceResponse::PipelinePlanned { profile, plan } = response.payload else {
            return Err("expected a pipeline plan response".into());
        };
        ensure(
            profile == PIPELINE_PROFILE && plan.scope == scope,
            "wrong pipeline plan",
        )?;
        ensure(
            runtime.engine().stats().next_run_number == 1,
            "planning enqueued a verification run",
        )?;
        self.plan = Some(plan);
        Ok(())
    }

    fn gates(&self) -> Result<&'static [PipelineGate], String> {
        self.plan
            .as_ref()
            .map(|plan| plan.gates)
            .ok_or_else(|| "no native gate plan".into())
    }
}

#[test]
fn native_ci_gate_contract() {
    let steps = Steps::<World>::new()
        .given("Forge can plan verification for an assigned feature branch", |world, _| {
            world.scope = Some(PipelineScope::Branch);
            Ok(())
        })
        .given("Forge can plan verification for main", |world, _| {
            world.scope = Some(PipelineScope::Main);
            Ok(())
        })
        .when("Forge constructs the native branch gate plan", |world, _| world.plan_gate())
        .when("Forge constructs the native main gate plan", |world, _| world.plan_gate())
        .then("the gate requires a coverage stage with an exclusive threshold of 85 percent", |world, _| {
            let threshold = world.gates()?.iter().find_map(|gate| match gate {
                PipelineGate::BranchLineCoverage(threshold) => Some(*threshold),
                _ => None,
            }).ok_or("native branch plan has no coverage stage")?;
            ensure(threshold.exclusive_percent() == 85, "wrong coverage threshold")?;
            ensure(!threshold.accepts(8500, 10000) && threshold.accepts(8501, 10000), "coverage threshold must be exclusive")
        })
        .then("the gate requires Playwright, QA harness, and PostgreSQL verification", |world, _| {
            let gates = world.gates()?;
            for required in [PipelineGate::PlaywrightJourneys, PipelineGate::QaHarness, PipelineGate::PostgreSqlIntegration] {
                ensure(gates.contains(&required), format!("native main plan is missing {required:?}"))?;
            }
            Ok(())
        })
        .then("the gate requires a K3s candidate smoke stage", |world, _| {
            ensure(world.gates()?.contains(&PipelineGate::CandidateK3sSmoke), "native main plan has no required K3s candidate smoke stage")
        })
        .then("compilation awaits an affected-crate selection and no unconditional workspace compilation is scheduled", |world, _| {
            let gates = world.gates()?;
            ensure(!gates.contains(&PipelineGate::BranchCompilation), "native main plan schedules unconditional compilation")?;
            let position = |step| gates.iter().position(|gate| *gate == PipelineGate::AffectedMainBuild(step));
            ensure(matches!((position(AffectedMainBuild::Plan), position(AffectedMainBuild::Compile)), (Some(selection), Some(compilation)) if selection < compilation), "native main plan must select affected crates before compiling")
        });

    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 3);
}
