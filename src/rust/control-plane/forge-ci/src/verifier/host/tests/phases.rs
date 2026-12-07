//! Branch refusals from the actual host scheduler with only external commands substituted.
use super::super::phases::{run, PhaseExit};
use forge_ci_common::native_policy::{
    native_phases_for_scope, native_stage_evidence, verify_passing_phases,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
const SCOPE: &str = "branch/feature-codex";
const FEATURES: &str = include_str!(
    "../../../../../../authoring/forge-scene/features/forge_pipeline_branch_verification.feature"
);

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
            Ok((if p.phase_id == self.failed { 1 } else { 0 }).into())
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
                Ok(124.into())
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

/// The phase scheduler receives process results at its normal command boundary.
#[test]
fn an_individual_rust_test_failure_is_bound_to_its_target_and_blocks_merge() {
    #[derive(Default)]
    struct Cases(Vec<(Outcome, String, Option<String>)>);
    let steps = Steps::<Cases>::new()
        .given("Forge can record individual failures from the required unit and component suites", |_,_| {
            ensure(native_phases_for_scope(SCOPE)?.iter().any(|p| p.phase_id=="backend-memory" && p.kind=="tests"),
                "branch policy has no in-memory suite")
        })
        .when("either suite reports a failed test", |w,_| {
            for (target,kind,name) in [("--lib","lib",None),("--test workspace_sync","test",Some("workspace_sync"))] {
                let mut case=Outcome { failed:"backend-memory".into(),..Default::default() };
                let previous=b"failures:\n    old::unrelated\n\ntest result: FAILED. 0 passed; 1 failed;\n\nerror: test failed, to rerun pass `--lib`\n";
                let output=format!("failures:\n    lease::refuses_stale_token\n\ntest result: FAILED. 12 passed; 1 failed; 0 ignored;\n\nerror: test failed, to rerun pass `-p forge-postgres {target}`\n");
                case.reason=run(SCOPE,&mut case.checks,&mut case.stages,|_,phase,_| {
                    case.launched.push(phase.phase_id.clone());
                    if phase.phase_id==case.failed {
                        let mut log=previous.to_vec(); log.extend(output.as_bytes());
                        Ok(PhaseExit {code:1,log:Some((log,previous.len()))})
                    } else { Ok(0.into()) }
                })?;
                w.0.push((case,kind.into(),name.map(str::to_owned)));
            }
            Ok(())
        })
        .then("the receipt identifies the failing test and its suite", |w,_| {
            for (case,kind,name) in &w.0 {
                case.failure()?;
                let failed=case.stages.iter().find(|s| s["status"]=="failed").ok_or("missing failed phase")?;
                let diagnostic=&failed["reported_test_failures"];
                ensure(failed["label"]=="backend-memory" && diagnostic["target"]["package"]=="forge-postgres" &&
                       diagnostic["target"]["kind"]==kind.as_str() && diagnostic["target"]["name"].as_str()==name.as_deref() &&
                       diagnostic["cases"]==json!(["lease::refuses_stale_token"]) && diagnostic["failed"]==1,
                       format!("misattributed test failure: {failed}"))?;
            }
            Ok(())
        })
        .then("the branch gate fails even if every other executed test passes", |w,_| {
            for (case,_,_) in &w.0 {
                ensure(case.checks.iter().take(case.checks.len()-1).all(|c|c["returncode"]==0),
                    "unexpected earlier failure")?;
                case.merge_refused()?;
            }
            Ok(())
        });
    assert_eq!(
        verify_scenarios(
            FEATURES,
            &steps,
            &["A single unit or component test failure blocks the merge"]
        )
        .unwrap()
        .scenarios,
        1
    );
}
