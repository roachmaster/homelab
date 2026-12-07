//! Persist bounded stage evidence from the protected result selected by the native verification worker.
use super::*;
use crate::publication::cicd_artifacts::StageEvidenceParams;
use crate::publication::native_ci_proofs::PassProofRead;
use forge_ci_common::{
    native_policy, pipeline_policy::branch_line_threshold, workspace_coverage::measured_receipt,
};

impl NativeJenkinsVerification {
    pub(super) fn persist_stage_artifacts(
        &mut self,
        binding: &Value,
        result: &Value,
        store: &mut dyn NativeCiStorePort,
    ) {
        let request = &binding["request"];
        let scope = &binding["scope"];
        let action = text(request, "action_id");
        if action.is_empty() {
            return;
        }
        let Some(receipt) = result.get("receipt").filter(|value| value.is_object()) else {
            return;
        };
        let results_root = &self.delivery.config.results_root;
        let receipt_sha = receipt["check_receipt_sha256"].as_str().filter(|value| {
            value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        // The transport observation has already verified the receipt. Only
        // enrich it from files still matching that exact protected evidence.
        let protected = receipt_sha
            .and_then(|digest| {
                self.delivery
                    .read_stage_proof(PassProofRead::VerificationResult {
                        path: results_root.join(format!("{action}.json")),
                    })
                    .ok()
                    .filter(|bytes| sha256_hex(bytes) == digest)
            })
            .and_then(|bytes| forge_ci_common::strict_json::strict_parse(&bytes).ok())
            .filter(Value::is_object);
        let full_receipt = protected.as_ref().unwrap_or(receipt);
        let log_bytes = full_receipt["log_sha256"].as_str().and_then(|digest| {
            self.delivery
                .read_stage_proof(PassProofRead::VerificationLog {
                    path: results_root.join(format!("{action}.log")),
                })
                .ok()
                .filter(|bytes| sha256_hex(bytes) == digest)
        });
        let receipt_sha = receipt_sha
            .map(str::to_string)
            .unwrap_or_else(|| sha256_hex(&canonical_bytes(full_receipt)));
        if let Some(provider) = &mut self.branch_provider {
            if provider.persistent_enabled() {
                if let Some(cache) = full_receipt.get("cache").filter(|value| value.is_object()) {
                    let raw_status = cache
                        .get("restore_status")
                        .and_then(Value::as_str)
                        .or_else(|| cache.get("status").and_then(Value::as_str))
                        .unwrap_or_default();
                    let status = if raw_status == "hit_main_seed" {
                        "hit_main"
                    } else {
                        raw_status
                    };
                    if ["hit_branch", "hit_main", "miss", "disabled"].contains(&status) {
                        let source_pub = binding.get("source_publication");
                        let profile = source_pub
                            .and_then(|value| value.get("agent_profile"))
                            .and_then(Value::as_str)
                            .map(|value| value.to_string());
                        let branch = source_pub
                            .and_then(|value| value.get("branch"))
                            .and_then(Value::as_str)
                            .map(|value| value.to_string())
                            .or_else(|| {
                                request
                                    .get("source_branch")
                                    .and_then(Value::as_str)
                                    .map(|value| value.to_string())
                            });
                        let profile = match profile {
                            Some(profile) => Some(profile),
                            None => store
                                .task_branch_scope(
                                    text(scope, "project_alias"),
                                    text(scope, "task_id"),
                                )
                                .ok()
                                .flatten()
                                .and_then(|info| {
                                    info.get("agent_profile")
                                        .and_then(Value::as_str)
                                        .map(|value| value.to_string())
                                }),
                        };
                        if let (Some(profile), Some(branch)) = (profile, branch) {
                            if branch != "main" {
                                let _ = provider.record_cache_sync(
                                    text(scope, "project_alias"),
                                    &profile,
                                    &branch,
                                    status,
                                    scope.get("task_id").and_then(Value::as_str),
                                    scope.get("correlation_id").and_then(Value::as_str),
                                );
                            }
                        }
                    }
                }
            }
        }
        let branch_scope = request
            .get("branch_scope")
            .and_then(Value::as_str)
            .unwrap_or("detached")
            .to_string();
        let params = StageEvidenceParams {
            project_alias: text(scope, "project_alias").to_string(),
            action_id: action.to_string(),
            correlation_id: text(scope, "correlation_id").to_string(),
            job_name: self.delivery.config.jenkins_job.clone(),
            commit_sha: text(request, "candidate_commit").to_string(),
            branch_scope: branch_scope.clone(),
            pipeline_scope: if branch_scope == "main" {
                "main".to_string()
            } else {
                "branch".to_string()
            },
            receipt_sha256: receipt_sha,
            task_id: scope
                .get("task_id")
                .and_then(Value::as_str)
                .map(|value| value.to_string()),
            build_number: receipt.get("build_number").and_then(Value::as_i64),
            branch_name: request
                .get("source_branch")
                .and_then(Value::as_str)
                .map(|value| value.to_string()),
        };
        let entries = crate::publication::cicd_artifacts::extract_stage_evidence_from_receipt(
            full_receipt,
            log_bytes.as_deref(),
            &params,
        );
        let coverage = protected
            .as_ref()
            .and_then(|raw| coverage_stage(raw, request, &params));
        for (evidence, chunks) in entries
            .into_iter()
            .chain(coverage.map(|stage| (stage, Vec::new())))
        {
            let _ = store.record_jenkins_stage_evidence(&evidence, &chunks);
        }
    }
}

/// A distinct stage preserves a failed threshold even when all Cargo commands passed.
fn coverage_stage(raw: &Value, request: &Value, params: &StageEvidenceParams) -> Option<Value> {
    if request["workflow_id"]
        .as_str()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .is_none()
        || !request["expected_main"].as_str().is_some_and(|s| {
            s.len() == 40 && s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        })
        || raw["version"] != 4
        || raw["verification_profile"] != native_policy::NATIVE_PROFILE
        || raw["verification_profile"] != request["verification_profile"]
        || raw["workflow_id"] != request["workflow_id"]
        || raw["expected_main"] != request["expected_main"]
        || raw["gate_manifest_sha256"] != request["gate_manifest_sha256"]
        || raw["gate_manifest_sha256"]
            != native_policy::native_gate_contract(&params.branch_scope).ok()?
        || raw["correlation_id"] != params.correlation_id
        || raw["action_id"] != params.action_id
        || raw["branch_scope"] != params.branch_scope
        || params.pipeline_scope != "branch"
        || raw["candidate_commit"] != params.commit_sha
        || raw["candidate_tree"] != request["candidate_tree"]
        || raw["candidate_commit"] != request["candidate_commit"]
    {
        return None;
    }
    let counts = measured_receipt(raw)?;
    let checks = native_policy::native_phases_for_scope(&params.branch_scope).ok()?;
    let observed = raw["checks"].as_array()?;
    if observed.len() != checks.len()
        || checks.len() >= 128
        || observed
            .iter()
            .zip(&checks)
            .enumerate()
            .any(|(i, (row, phase))| {
                row["index"].as_u64() != Some(i as u64)
                    || row["returncode"].as_i64() != Some(0)
                    || row["argv"] != json!(phase.argv)
            })
    {
        return None;
    }
    let mut markers = raw["stages"]
        .as_array()?
        .iter()
        .filter(|s| s["name"] == "workspace_line_coverage");
    let status = markers.next()?["status"].as_str()?;
    let passed = branch_line_threshold().accepts(counts.covered_lines, counts.measured_lines);
    if markers.next().is_some() || status != if passed { "passed" } else { "failed" } {
        return None;
    }
    let label = format!(
        "Workspace line coverage ({} of {} lines)",
        counts.covered_lines, counts.measured_lines
    );
    let error = (!passed).then(|| {
        format!(
            "Workspace line coverage must exceed {}%.",
            counts.required_exclusive_percent
        )
    });
    Some(
        json!({"project_alias":params.project_alias,"action_id":params.action_id,"stage_index":checks.len(),
        "correlation_id":params.correlation_id,"task_id":params.task_id,"job_name":params.job_name,
        "build_number":params.build_number,"commit_sha":params.commit_sha,"branch_name":params.branch_name,
        "branch_scope":params.branch_scope,"pipeline_scope":"branch","logical_stage_id":"workspace-line-coverage",
        "phase_id":"workspace-line-coverage","phase_kind":"coverage","label":label,"status":status,"error_excerpt":error,
        "test_summary":{"workspace_line_coverage":counts},"log_byte_count":0,"log_chunk_count":0,"receipt_sha256":params.receipt_sha256}),
    )
}

#[cfg(test)]
#[path = "coverage_projection_tests.rs"]
mod tests;
