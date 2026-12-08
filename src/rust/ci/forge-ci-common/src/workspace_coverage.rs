//! Candidate-bound line counts exchanged between the protected verifier and publication worker.
use crate::pipeline_policy::branch_line_threshold;
use serde::{Deserialize, Serialize};

/// Fixed arguments shared by the trusted collector and its canonical policy manifest.
pub const BUILD_AND_TEST: &[&str] = &[
    "--workspace",
    "--offline",
    "--locked",
    "--jobs",
    "4",
    "--no-report",
];
pub const REPORT: &[&str] = &["report", "--json", "--summary-only"];
pub const PREBUILD_RUNNER: &str = "/usr/bin/true";
pub const RAW_PROFILE: &str = "forge-%p-%m.profraw";

// The default wrapper instruments only the invoking workspace. Instrument
// sibling dependencies so calls from a consumer contribute to their line hits.
pub const PEER_BUILD_AND_TEST: &[&str] = &[
    "--workspace",
    "--offline",
    "--locked",
    "--jobs",
    "4",
    "--no-report",
    "--no-rustc-wrapper",
];
// Tokens expand to escaped absolute paths fixed by the installed verifier.
pub const PEER_IGNORE: &str = r"^{compile_registry}/|^{source_root}/(.*/)?(tests|examples|benches)/|^{source_root}/(.*/)?(tests\.rs|[0-9a-zA-Z_-]+[_-]tests\.rs)$";
pub const PEER_SUMMARY: &[&str] = &["report", "--json", "--summary-only"];
pub const PEER_LINES: &[&str] = &["report", "--lcov", "--skip-functions"];

pub fn peer_policy() -> serde_json::Value {
    serde_json::json!({
        "version": 2, "collector": "cargo-llvm-cov", "collector_version": "0.9.2",
        "workspaces": crate::release_inputs::PEER_WORKSPACES,
        "prebuild_runner": PREBUILD_RUNNER, "test": PEER_BUILD_AND_TEST,
        "fresh_raw_profile": RAW_PROFILE, "separate_auxiliary_target": true,
        "precompiled_object_inventory": 1, "disable_disposable_postgres": true,
        "summary": PEER_SUMMARY, "lines": PEER_LINES, "ignore_filename_regex": PEER_IGNORE,
        "object_and_profile_identities": "sorted-relative-path-dev-inode-ctime-size",
        "aggregate": "tracked-source-executable-line-union-v1",
        "exclusive_line_percent": branch_line_threshold().exclusive_percent()
    })
}

/// The verifier constructs this from the reporter's own stdout. A delivery
/// consumer accepts it only inside the protected receipt for the same action.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceCoverage {
    pub action_id: String,
    pub candidate_commit: String,
    pub candidate_tree: String,
    pub report_sha256: String,
    pub policy_manifest_sha256: String,
    pub required_exclusive_percent: u8,
    pub covered_lines: u64,
    pub measured_lines: u64,
}

impl WorkspaceCoverage {
    /// Verify the gate against exact integers. The planning declaration owns
    /// the threshold. Reusing another action's counts never authorizes a merge.
    pub fn qualifies(&self, action: &str, commit: &str, tree: &str) -> bool {
        self.bound_to(action, commit, tree)
            && branch_line_threshold().accepts(self.covered_lines, self.measured_lines)
    }

    fn bound_to(&self, action: &str, commit: &str, tree: &str) -> bool {
        let valid_hex =
            |v: &str, n| v.len() == n && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let threshold = branch_line_threshold();
        self.action_id == action
            && !action.is_empty()
            && self.candidate_commit == commit
            && self.candidate_tree == tree
            && valid_hex(commit, 40)
            && valid_hex(tree, 40)
            && valid_hex(&self.report_sha256, 64)
            && self.required_exclusive_percent == threshold.exclusive_percent()
            && self.measured_lines > 0
            && self.covered_lines <= self.measured_lines
    }
}

/// Check the typed line evidence within a protected result for its declared action.
pub fn qualifying_receipt(result: &serde_json::Value) -> bool {
    measured_receipt(result).is_some_and(|proof| {
        branch_line_threshold().accepts(proof.covered_lines, proof.measured_lines)
    })
}

/// Read valid numerical evidence, including measurements below the merge threshold.
/// The enclosing receipt has to be acquired from the protected result store by the caller.
pub fn measured_receipt(result: &serde_json::Value) -> Option<WorkspaceCoverage> {
    let proof: WorkspaceCoverage =
        serde_json::from_value(result.get("workspace_line_coverage")?.clone()).ok()?;
    let scope = result["branch_scope"].as_str()?;
    (crate::native_policy::requires_workspace_line_coverage(scope) == Ok(true)
        && (match result.get("policy_sha256") {
            None => crate::native_policy::native_manifest_sha256(scope).ok()?,
            Some(policy) => {
                crate::native_policy::native_manifest_sha256_for_policy(scope, policy.as_str()?)
                    .ok()?
            }
        }) == proof.policy_manifest_sha256
        && proof.bound_to(
            result["action_id"].as_str()?,
            result["candidate_commit"].as_str()?,
            result["candidate_tree"].as_str()?,
        ))
    .then_some(proof)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proof_is_exclusive_and_bound_to_its_action_and_both_git_identities() {
        let commit = "a".repeat(40);
        let tree = "b".repeat(40);
        let mut receipt = WorkspaceCoverage {
            action_id: "attempt-17".into(),
            candidate_commit: commit.clone(),
            candidate_tree: tree.clone(),
            report_sha256: "c".repeat(64),
            policy_manifest_sha256: crate::native_policy::native_manifest_sha256("branch/test")
                .unwrap(),
            required_exclusive_percent: 85,
            covered_lines: 85001,
            measured_lines: 100000,
        };
        assert!(receipt.qualifies("attempt-17", &commit, &tree));
        assert!(!receipt.qualifies("attempt-18", &commit, &tree));
        assert!(!receipt.qualifies("attempt-17", &tree, &commit));
        for (covered, total) in [(85000, 100000), (84999, 100000), (100001, 100000), (0, 0)] {
            receipt.covered_lines = covered;
            receipt.measured_lines = total;
            assert!(!receipt.qualifies("attempt-17", &commit, &tree));
        }
    }
}
