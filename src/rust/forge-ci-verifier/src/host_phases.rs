//! Execute the closed CI policy in order and distinguish a check that failed
//! from required checks that were never launched.
use forge_jenkins::native_policy::{
    native_phases_for_scope, requires_workspace_line_coverage, NativeCiPhase,
};
use serde_json::{json, Value};
use std::time::Instant;

pub(super) fn run(
    scope: &str,
    checks: &mut Vec<Value>,
    stages: &mut Vec<Value>,
    mut execute: impl FnMut(usize, &NativeCiPhase, &mut Vec<Value>) -> Result<i32, String>,
) -> Result<Option<String>, String> {
    let phases = native_phases_for_scope(scope)?;
    for (index, phase) in phases.iter().enumerate() {
        let start = Instant::now();
        let outcome = execute(index, phase, stages);
        if let Ok(code) = outcome {
            checks.push(json!({"index":index,"argv":phase.argv,"returncode":code}));
            stages.push(json!({"name":format!("check_{index}"),"label":phase.phase_id,
                "status":if code==0 {"passed"}else{"failed"},"returncode":code,"elapsed_ms":start.elapsed().as_millis()}));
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
        return outcome.map(|code| {
            Some(
                if code == 124 {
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
