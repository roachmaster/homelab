//! Branch refusals from the actual host scheduler with only external commands substituted.
use super::run;
use forge_jenkins::native_policy::{
    native_phases_for_scope, native_stage_evidence, verify_passing_phases,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
const SCOPE: &str = "branch/feature-codex";
const FEATURES: &str =
    include_str!("../../forge-scene/features/forge_pipeline_branch_verification.feature");

#[derive(Default)]
struct Outcome {
    launched: Vec<String>,
    checks: Vec<Value>,
    stages: Vec<Value>,
    failed: String,
    reason: Option<String>,
}
impl Outcome {
    fn fail(&mut self, target: &str) -> Result<(), String> {
        let phases = native_phases_for_scope(SCOPE)?;
        self.failed = phases
            .iter()
            .find(|p| p.phase_id == target || p.kind == target)
            .ok_or("missing required phase")?
            .phase_id
            .clone();
        self.reason = run(SCOPE, &mut self.checks, &mut self.stages, |_, p, _| {
            self.launched.push(p.phase_id.clone());
            Ok(if p.phase_id == self.failed { 1 } else { 0 })
        })?;
        Ok(())
    }
    fn failure(&self) -> Result<(), String> {
        let witness = native_stage_evidence(SCOPE, &json!(self.checks), self.reason.as_deref())?;
        let last = witness["phase_results"]
            .as_array()
            .and_then(|r| r.last())
            .ok_or("missing executed phase")?;
        ensure(
            self.reason.as_deref() == Some("checks_failed")
                && last["phase_id"] == self.failed
                && last["returncode"] == 1
                && self.launched.last() == Some(&self.failed),
            "failed branch phase differs from last executed command",
        )
    }
    fn skipped(&self) -> Result<(), String> {
        let plan = native_phases_for_scope(SCOPE)?;
        ensure(
            self.launched.len() < plan.len()
                && self
                    .launched
                    .iter()
                    .eq(plan.iter().take(self.launched.len()).map(|p| &p.phase_id)),
            "worker launched out of order or continued past the failure",
        )?;
        let remaining = self
            .stages
            .iter()
            .filter(|s| s["status"] == "not_run")
            .collect::<Vec<_>>();
        ensure(
            remaining.len() == plan.len() - self.launched.len() + 1
                && plan
                    .iter()
                    .skip(self.launched.len())
                    .zip(&remaining)
                    .all(|(p, s)| {
                        s["label"] == p.phase_id
                            && s["blocked_by"] == self.failed
                            && s.get("returncode").is_none()
                    })
                && remaining.last().is_some_and(|s| {
                    s["name"] == "workspace_line_coverage" && s["blocked_by"] == self.failed
                }),
            "downstream phases or coverage incorrectly recorded as executed",
        )
    }
    fn merge_refused(&self) -> Result<(), String> {
        let mut receipt =
            native_stage_evidence(SCOPE, &json!(self.checks), self.reason.as_deref())?;
        receipt["checks"] = json!(self.checks);
        receipt["failure"] = json!(self.reason);
        ensure(
            verify_passing_phases(SCOPE, &receipt).is_err(),
            "failed phases qualified for publication",
        )?;
        receipt["failure"] = Value::Null;
        ensure(
            verify_passing_phases(SCOPE, &receipt).is_err(),
            "changing only the result label authorized the executed prefix",
        )
    }
}
#[test]
fn a_failed_import_or_compile_stops_the_branch_and_refuses_merge_qualification() {
    let steps=Steps::<Outcome>::new()
        .given("Forge can record each required branch stage separately", |_,_|ensure(native_phases_for_scope(SCOPE)?.iter().any(|p|p.phase_id=="imports"),"no import phase"))
        .given("Forge can distinguish a successful compile from a compilation error", |_,_|ensure(native_phases_for_scope(SCOPE)?.iter().any(|p|p.kind=="compilation"),"no compile phase"))
        .when("the import or public re-export check fails", |w,_|w.fail("imports"))
        .when("formatting and import checks pass but compilation fails",|w,_|w.fail("compilation"))
        .then("the branch verdict is failed and identifies the failed stage",|w,_|w.failure())
        .then("compilation and the remaining required stages are recorded as not run",|w,_|w.skipped())
        .then("the candidate stays blocked from merge",|w,_|w.merge_refused())
        .then("the receipt identifies the compilation error and records the downstream checks as not run",|w,_|{w.failure()?;w.skipped()})
        .then("the candidate is ineligible for merge",|w,_|w.merge_refused());
    assert_eq!(
        verify_scenarios(
            FEATURES,
            &steps,
            &[
                "A failed branch stage stops the candidate",
                "A compilation error blocks the merge"
            ]
        )
        .unwrap()
        .scenarios,
        2
    );
}

#[test]
fn unconfirmed_execution_or_a_deadline_never_launches_the_next_check() {
    for unavailable in [false, true] {
        let (mut checks, mut stages) = (Vec::new(), Vec::new());
        let mut calls = 0;
        let outcome = run(SCOPE, &mut checks, &mut stages, |_, _, _| {
            calls += 1;
            if unavailable {
                Err("progress response lost".into())
            } else {
                Ok(124)
            }
        });
        assert_eq!(calls, 1);
        assert_eq!(checks.len(), usize::from(!unavailable));
        if unavailable {
            assert!(outcome.is_err());
        } else {
            assert_eq!(outcome.unwrap().as_deref(), Some("cancelled_or_timed_out"));
        }
        assert_eq!(stages.last().unwrap()["status"], "not_run");
    }
}
