//! Read the live ruleset and apply the declared table in one nftables transaction.

use super::model::Policy;
use super::nft::{self, Ruleset};
use super::HostFirewallError;
use forge_clients::process::{EnvPolicy, ProcessOps, StdioPolicy, TimeoutPolicy};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;

/// Whether the host ruleset already matched the declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Converged,
    Applied,
}

/// One reconcile pass. `shadows_removed` names `family table` pairs deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReconcileReport {
    pub outcome: Outcome,
    pub shadows_removed: Vec<String>,
}

/// Validate the candidate, then converge shadow tables and the declared table.
///
/// A self-lockout candidate returns [`HostFirewallError::SelfLockout`] before
/// any `nft` process runs. Counter and handle differences are not drift.
/// The apply, when needed, is one `nft -f -` transaction.
pub fn reconcile(
    proc: &dyn ProcessOps,
    policy: &Policy,
) -> Result<ReconcileReport, HostFirewallError> {
    policy.check_lockout()?;
    let live = list_ruleset(proc)?;
    let shadows = nft::shadow_tables(&live, &policy.table);
    let drifted = nft::table_drifted(&live, &policy.table);
    if shadows.is_empty() && !drifted {
        return Ok(ReconcileReport {
            outcome: Outcome::Converged,
            shadows_removed: Vec::new(),
        });
    }
    let delete_declared_first = drifted && nft::base_chains_incompatible(&live, &policy.table);
    let script = nft::transaction_script(
        &policy.ruleset,
        &policy.table,
        &shadows,
        drifted,
        delete_declared_first,
    );
    apply_ruleset(proc, &script)?;
    Ok(ReconcileReport {
        outcome: Outcome::Applied,
        shadows_removed: shadows
            .iter()
            .map(|table| format!("{} {}", table.family, table.name))
            .collect(),
    })
}

fn list_ruleset(proc: &dyn ProcessOps) -> Result<Ruleset, HostFirewallError> {
    let response = nft(proc, &["--json", "list", "ruleset"], None)?;
    let stdout = std::str::from_utf8(&response.stdout).map_err(|_| HostFirewallError::Nft {
        action: "list".into(),
        detail: "ruleset JSON is not UTF-8".into(),
    })?;
    nft::parse_nft_json(stdout)
}

fn apply_ruleset(proc: &dyn ProcessOps, script: &str) -> Result<(), HostFirewallError> {
    let _response = nft(proc, &["-f", "-"], Some(script.as_bytes().to_vec()))?;
    Ok(())
}

fn nft(
    proc: &dyn ProcessOps,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> Result<forge_clients::process::ProcessResponse, HostFirewallError> {
    let mut call = proc.call("/usr/sbin/nft");
    for arg in args {
        call = call.arg(*arg);
    }
    if let Some(bytes) = stdin {
        call = call.stdin_bytes(bytes);
    }
    let response = call
        .env(EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::new(),
        })
        .stdio(StdioPolicy::Capture {
            max_stdout: Some(2 * 1024 * 1024),
            max_stderr: Some(64 * 1024),
            discard_stderr: false,
        })
        .timeout(TimeoutPolicy::Bounded(Duration::from_secs(15)))
        .execute()
        .map_err(|err| HostFirewallError::Process(err.to_string()))?;
    if response.stdout_truncated || response.stderr_truncated {
        return Err(HostFirewallError::Nft {
            action: args.join(" "),
            detail: "nftables output exceeded the capture cap".into(),
        });
    }
    if !response.status.success() {
        let stderr = String::from_utf8_lossy(&response.stderr);
        return Err(HostFirewallError::Nft {
            action: args.join(" "),
            detail: format!(
                "exit {}: {}",
                response.status.code_or_neg_signal(),
                stderr.trim()
            ),
        });
    }
    Ok(response)
}
