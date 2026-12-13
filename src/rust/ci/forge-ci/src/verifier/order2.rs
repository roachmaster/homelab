//! Bind a guardian candidate to the native verifier's prepared action packet.

use crate::verifier::{admission::hex, ActionRequest};
use forge_ci_common::{
    native_policy::native_stage_evidence,
    order2::{Candidate, Outcome, Receipt},
};
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::Write, time::Duration};

pub(crate) const SCOPE: &str = "branch/order2";
pub const ERROR_EXIT: i32 = 2;

pub(super) fn candidate_args(args: &[String]) -> Result<Candidate, String> {
    let [oid, tree] = args else {
        return Err("expected candidate commit and tree".into());
    };
    let candidate = Candidate {
        oid: oid.clone(),
        tree: tree.clone(),
    };
    candidate
        .valid()
        .then_some(candidate)
        .ok_or_else(|| "expected lowercase SHA-1 commit and tree".into())
}

/// Forward a candidate-bound verdict from the fixed privileged entry point.
pub fn launch(
    args: &[String],
    process: &impl IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
    mut stdout: impl Write,
) -> Result<i32, String> {
    let candidate = candidate_args(args)?;
    let reply = process
        .execute(ProcessRequest {
            argv: [
                "/usr/bin/sudo",
                "-n",
                "--",
                "/usr/local/libexec/forge-native-ci-check",
                "--order2",
                &candidate.oid,
                &candidate.tree,
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            cwd: Some("/".into()),
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: Default::default(),
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(64 * 1024),
                max_stderr: None,
                discard_stderr: true,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(880)),
            teardown: TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(5),
                kill_wait: Duration::from_secs(5),
            },
            credentials: None,
        })
        .map_err(|_| "native_order2_verifier_unavailable")?;

    if reply.timed_out || reply.stdout_truncated || !reply.cleanup_confirmed {
        return Err("native_order2_execution_unconfirmed".into());
    }
    let parsed = forge_ci_common::strict_json::strict_parse(&reply.stdout)
        .map_err(|_| "native_order2_receipt_invalid")?;
    let receipt: Receipt =
        serde_json::from_value(parsed).map_err(|_| "native_order2_receipt_invalid")?;
    let exit = match receipt.outcome {
        Outcome::Pass => 0,
        Outcome::Fail { .. } => 1,
    };
    if receipt.candidate != candidate || reply.status.code() != Some(exit) {
        return Err("native_order2_receipt_mismatch".into());
    }
    stdout
        .write_all(&reply.stdout)
        .map_err(|_| "order2_receipt_write_failed")?;
    Ok(exit)
}

pub(crate) fn action_id(candidate: &Candidate) -> String {
    let hash = Sha256::new()
        .chain_update(b"forge-order2-action-v1\0")
        .chain_update(candidate.oid.as_bytes())
        .chain_update(candidate.tree.as_bytes())
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

pub(super) fn check_request(request: &ActionRequest, candidate: &Candidate) -> Result<(), String> {
    if request.branch_scope != SCOPE
        || request.candidate_commit != candidate.oid
        || request.candidate_tree != candidate.tree
    {
        return Err("order2_request_identity_mismatch".into());
    }
    Ok(())
}

/// Render only a confirmed native check verdict. Setup, timeout and cleanup
/// errors have no Order-2 receipt and are returned to the CLI as exit 2.
pub(super) fn write_receipt(
    candidate: Candidate,
    result: &Value,
    mut stdout: impl Write,
) -> Result<i32, String> {
    if result["version"] != 4
        || result["action_id"] != action_id(&candidate)
        || result["candidate_commit"] != candidate.oid
        || result["candidate_tree"] != candidate.tree
        || result["branch_scope"] != SCOPE
        || result["cleanup_confirmed"] != true
    {
        return Err("order2_result_identity_or_cleanup_unconfirmed".into());
    }

    let (outcome, exit) = match (result["status"].as_str(), result.get("failure")) {
        (Some("passed"), Some(Value::Null)) => {
            native_stage_evidence(SCOPE, &result["checks"], None)?;
            (Outcome::Pass, 0)
        }
        (Some("failed"), Some(reason)) if reason == "checks_failed" => {
            let evidence = native_stage_evidence(SCOPE, &result["checks"], Some("checks_failed"))?;
            let phase = evidence["phase_results"]
                .as_array()
                .and_then(|phases| phases.last())
                .ok_or("order2_failed_phase_unconfirmed")?;
            let code = phase["returncode"].as_i64().ok_or("order2_invalid_exit")?;
            let target = phase["phase_id"].as_str().ok_or("order2_invalid_phase")?;
            // 124/125 are reserved for timeout/helper setup. Signal exits also
            // provide insufficient evidence for a candidate failure.
            if !(1..124).contains(&code) {
                return Err("order2_failed_phase_unconfirmed".into());
            }
            (
                Outcome::Fail {
                    repro_target: target.into(),
                    summary: format!("Native verifier phase {target} exited with status {code}"),
                    artifact_sha256: result["log_sha256"]
                        .as_str()
                        .filter(|hash| hex(hash, 64))
                        .ok_or("order2_native_log_digest_missing")?
                        .into(),
                },
                1,
            )
        }
        _ => return Err("order2_verification_unavailable".into()),
    };
    serde_json::to_writer(&mut stdout, &Receipt { candidate, outcome })
        .map_err(|_| "order2_receipt_write_failed")?;
    stdout
        .write_all(b"\n")
        .map_err(|_| "order2_receipt_write_failed")?;
    Ok(exit)
}
