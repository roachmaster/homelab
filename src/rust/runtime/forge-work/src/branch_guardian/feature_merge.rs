//! Candidate-bound Stage 1 policy for PR-ready notifications.

use super::Revision;
use crate::event_delivery::{StageOneArtifactRef, WorkspacePrReady};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const MAX_REPORT_BYTES: usize = 16 * 1024;

pub struct EvidenceRule {
    pub suite: String,
    pub execution_profile: String,
    pub verifier: String,
}

pub struct FeatureMergePolicy {
    pub version: String,
    pub unit_test_run: EvidenceRule,
    pub component_test_report: EvidenceRule,
}

/// The resolver derives the verifier from authenticated storage or a verified
/// attestation. The artifact body cannot assign its own verifier identity.
pub struct ResolvedArtifact {
    pub authenticated_verifier: String,
    pub body: Vec<u8>,
}

pub struct RemotePullRequest {
    pub number: u64,
    pub head_branch: String,
    pub base_branch: String,
    pub head: Revision,
}

#[derive(Debug, Eq, PartialEq)]
pub struct TransitionBlockDecision {
    pub transition: &'static str,
    pub rule_id: &'static str,
    pub policy_version: String,
    pub evidence_ref: String,
    pub resolution: &'static str,
}

#[derive(Debug, Eq, PartialEq)]
pub struct CheckedFeatureMerge {
    pr_number: u64,
    head_sha: String,
}

impl CheckedFeatureMerge {
    pub const fn pr_number(&self) -> u64 {
        self.pr_number
    }

    pub fn expected_head(&self) -> &str {
        &self.head_sha
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReportResult {
    Passed,
    Failed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    schema_version: u16,
    policy_version: String,
    suite: String,
    execution_profile: String,
    result: ReportResult,
    candidate_tree_sha: String,
}

impl FeatureMergePolicy {
    /// The caller must persist a denial before settling delivery. The accepted
    /// head is the value the merge API must compare atomically.
    pub fn check(
        &self,
        ready: &WorkspacePrReady,
        remote: &RemotePullRequest,
        unit: Option<&ResolvedArtifact>,
        component: Option<&ResolvedArtifact>,
    ) -> Result<CheckedFeatureMerge, TransitionBlockDecision> {
        let decision = |rule_id, evidence_ref, resolution| TransitionBlockDecision {
            transition: "feature-to-main",
            rule_id,
            policy_version: self.version.clone(),
            evidence_ref,
            resolution,
        };
        if ready.validate().is_err()
            || remote.number != ready.pr_number
            || remote.head_branch != ready.workspace.branch
            || remote.base_branch != "main"
            || remote.head.oid != ready.workspace.head_sha
            || remote.head.tree != ready.candidate_tree_sha
        {
            return Err(decision(
                "stage1.pr-head",
                format!("pull/{}", ready.pr_number),
                "Publish PR-ready for the current PR head and candidate tree.",
            ));
        }
        for (rule_id, rule, reference, resolved) in [
            ("stage1.unit-test-run", &self.unit_test_run, &ready.unit_test_run, unit),
            (
                "stage1.component-test-report",
                &self.component_test_report,
                &ready.component_test_report,
                component,
            ),
        ] {
            let Some(artifact) = resolved else {
                return Err(decision(
                    rule_id,
                    reference.locator.clone(),
                    "Supply the missing artifact from the prescribed verifier.",
                ));
            };
            if let Err(resolution) = self.check_artifact(rule, reference, artifact, &remote.head.tree) {
                return Err(decision(rule_id, reference.locator.clone(), resolution));
            }
        }
        Ok(CheckedFeatureMerge {
            pr_number: ready.pr_number,
            head_sha: remote.head.oid.clone(),
        })
    }

    fn check_artifact(
        &self,
        rule: &EvidenceRule,
        reference: &StageOneArtifactRef,
        artifact: &ResolvedArtifact,
        tree: &str,
    ) -> Result<(), &'static str> {
        if rule.verifier.is_empty() || artifact.authenticated_verifier != rule.verifier {
            return Err("Supply evidence authenticated by the prescribed verifier.");
        }
        if artifact.body.len() > MAX_REPORT_BYTES
            || format!("{:x}", Sha256::digest(&artifact.body)) != reference.sha256
        {
            return Err("Supply the exact bounded artifact identified by the digest.");
        }
        let raw = std::str::from_utf8(&artifact.body)
            .map_err(|_| "Supply a schema-valid Stage 1 report.")?;
        let decoded = crate::strict_json::parse_strict(raw)
            .map_err(|_| "Supply a schema-valid Stage 1 report.")?;
        let report: Report = serde_json::from_value(decoded)
            .map_err(|_| "Supply a schema-valid Stage 1 report.")?;
        if report.schema_version != 1 {
            return Err("Supply a schema-valid Stage 1 report.");
        }
        if self.version.is_empty()
            || rule.suite.is_empty()
            || rule.execution_profile.is_empty()
            || report.policy_version != self.version
            || report.suite != rule.suite
            || report.execution_profile != rule.execution_profile
        {
            return Err("Run the prescribed suite and execution profile under the active policy.");
        }
        if report.candidate_tree_sha != tree {
            return Err("Run the suite against the candidate tree at the current PR head.");
        }
        if !matches!(report.result, ReportResult::Passed) {
            return Err("Resolve the failing suite and supply passing evidence for this tree.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_delivery::WorkspacePvcReady;
    use serde_json::json;
    use uuid::Uuid;

    fn evidence(
        rule: &EvidenceRule,
        tree: &str,
        result: &str,
    ) -> (ResolvedArtifact, StageOneArtifactRef) {
        let body = serde_json::to_vec(&json!({
            "schema_version": 1,
            "policy_version": "stage1-1",
            "suite": rule.suite,
            "execution_profile": rule.execution_profile,
            "result": result,
            "candidate_tree_sha": tree,
        }))
        .unwrap();
        let reference = StageOneArtifactRef {
            locator: format!("artifact/{}", rule.suite),
            sha256: format!("{:x}", Sha256::digest(&body)),
        };
        (
            ResolvedArtifact {
                authenticated_verifier: rule.verifier.clone(),
                body,
            },
            reference,
        )
    }

    #[test]
    fn stage_one_requires_two_trusted_passing_artifacts_at_the_remote_head() {
        let policy = FeatureMergePolicy {
            version: "stage1-1".into(),
            unit_test_run: EvidenceRule {
                suite: "unit".into(),
                execution_profile: "stage1".into(),
                verifier: "forge-ci".into(),
            },
            component_test_report: EvidenceRule {
                suite: "component".into(),
                execution_profile: "stage1".into(),
                verifier: "forge-ci".into(),
            },
        };
        let mut remote = RemotePullRequest {
            number: 13,
            head_branch: "feature/codex".into(),
            base_branch: "main".into(),
            head: Revision {
                oid: "1".repeat(40),
                tree: "2".repeat(40),
            },
        };
        let (unit, unit_ref) = evidence(&policy.unit_test_run, &remote.head.tree, "passed");
        let (mut component, component_ref) =
            evidence(&policy.component_test_report, &remote.head.tree, "passed");
        let mut ready = WorkspacePrReady {
            workspace: WorkspacePvcReady {
                owner: "mission-control".into(),
                project: "homelab".into(),
                agent: "codex".into(),
                namespace: "cicd".into(),
                claim: "forge-codex-proxy-smoke-workspace".into(),
                lease: Uuid::new_v4(),
                branch: remote.head_branch.clone(),
                head_sha: remote.head.oid.clone(),
            },
            work_item_id: Uuid::new_v4(),
            pr_number: remote.number,
            candidate_tree_sha: remote.head.tree.clone(),
            unit_test_run: unit_ref,
            component_test_report: component_ref,
        };
        let allowed = policy.check(&ready, &remote, Some(&unit), Some(&component)).unwrap();
        assert_eq!(allowed.pr_number(), remote.number);
        assert_eq!(allowed.expected_head(), remote.head.oid);

        let missing = policy.check(&ready, &remote, Some(&unit), None).unwrap_err();
        assert_eq!(missing.rule_id, "stage1.component-test-report");
        assert!(missing.resolution.contains("missing artifact"));

        component.authenticated_verifier = "workspace-codex".into();
        let untrusted = policy.check(&ready, &remote, Some(&unit), Some(&component)).unwrap_err();
        assert!(untrusted.resolution.contains("authenticated"));

        let (failed, failed_ref) =
            evidence(&policy.component_test_report, &remote.head.tree, "failed");
        ready.component_test_report = failed_ref;
        let rejected = policy.check(&ready, &remote, Some(&unit), Some(&failed)).unwrap_err();
        assert_eq!(rejected.rule_id, "stage1.component-test-report");
        assert!(rejected.resolution.contains("failing suite"));

        remote.head.oid = "3".repeat(40);
        let moved = policy.check(&ready, &remote, Some(&unit), Some(&failed)).unwrap_err();
        assert_eq!(moved.rule_id, "stage1.pr-head");
    }
}
