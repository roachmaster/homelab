//! Execute the closed CI policy in order and distinguish a check that failed
//! from required checks that were never launched.
#[path = "failed_test_evidence.rs"]
mod test_evidence;
use forge_ci_common::native_policy::{
    native_phases_for_scope, requires_workspace_line_coverage, NativeCiPhase,
};
use serde_json::{json, Value};
use std::time::Instant;
/// Only the protected host supplies command output; the recorded exit controls admission.
pub(super) struct PhaseExit {
    pub(super) code: i32,
    pub(super) log: Option<(Vec<u8>, usize)>,
}

impl From<i32> for PhaseExit {
    fn from(code: i32) -> Self {
        Self { code, log: None }
    }
}

pub(super) fn run(
    scope: &str,
    checks: &mut Vec<Value>,
    stages: &mut Vec<Value>,
    mut execute: impl FnMut(usize, &NativeCiPhase, &mut Vec<Value>) -> Result<PhaseExit, String>,
) -> Result<Option<String>, String> {
    let phases = native_phases_for_scope(scope)?;
    for (index, phase) in phases.iter().enumerate() {
        let start = Instant::now();
        let outcome = execute(index, phase, stages);
        if let Ok(exit) = &outcome {
            let code = exit.code;
            checks.push(json!({"index":index,"argv":phase.argv,"returncode":code}));
            let mut stage = json!({"name":format!("check_{index}"),"label":phase.phase_id,
                "status":if code==0 {"passed"}else{"failed"},"returncode":code,"elapsed_ms":start.elapsed().as_millis()});
            if code != 0 && phase.kind == "tests" {
                if let Some(tests) = exit
                    .log
                    .as_ref()
                    .and_then(|(bytes, offset)| bytes.get(*offset..))
                    .and_then(test_evidence::failed_cases)
                {
                    stage["reported_test_failures"] = tests;
                }
            }
            stages.push(stage);
            if code == 0 {
                continue;
            }
        }
        let name = format!("check_{index}");
        if outcome.is_err() && !stages.last().is_some_and(|s| s["name"] == name) {
            stages.push(json!({"name":name,"label":phase.phase_id,"status":"unavailable","reason":"phase_result_unconfirmed"}));
        }
        for (later, skipped) in phases.iter().enumerate().skip(index + 1) {
            stages.push(
                json!({"name":format!("check_{later}"),"label":skipped.phase_id,
                "status":"not_run","blocked_by":phase.phase_id}),
            );
        }
        if requires_workspace_line_coverage(scope)? {
            stages.push(json!({"name":"workspace_line_coverage","status":"not_run","blocked_by":phase.phase_id}));
        }
        return outcome.map(|exit| {
            Some(
                if exit.code == 124 {
                    "cancelled_or_timed_out"
                } else {
                    "checks_failed"
                }
                .into(),
            )
        });
    }
    Ok(None)
}

#[cfg(test)]
#[path = "host_phases_test.rs"]
mod tests;
