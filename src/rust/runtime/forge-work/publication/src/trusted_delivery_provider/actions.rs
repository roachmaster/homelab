use std::path::PathBuf;

use serde_json::{json, Value};

use crate::publication::artifact_identity::VerificationPolicySnapshot;
use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::durable_files::{durable_json, read_private};
use crate::publication::external_identity::{ci_policy_body, ExternalCandidateIdentityProvider};
use crate::publication::identity_store::read_identity_snapshot;
use crate::publication::publication_clients::artifact_guard;
use crate::publication::trusted_delivery::{
    canonical_bytes, contract_for_config, gate_ref, sha, validate_uid, DeliveryError,
    DeliveryResult, RequireLease,
};

use super::*;

impl TrustedDeliveryPort {
    pub fn parameters(&self, request: &Value) -> DeliveryResult<Value> {
        Ok(json!({
            "FORGE_ACTION_ID": validate_uid(request["action_id"].as_str().unwrap_or_default())?,
            "FORGE_WORKFLOW_ID": validate_uid(request["workflow_id"].as_str().unwrap_or_default())?,
            "FORGE_CANDIDATE_COMMIT": sha(request["candidate_commit"].as_str().unwrap_or_default())?,
            "FORGE_CANDIDATE_TREE": sha(request["candidate_tree"].as_str().unwrap_or_default())?,
            "FORGE_EXPECTED_MAIN": sha(request["integration_base"].as_str().unwrap_or_default())?,
            "FORGE_GATE_MANIFEST": gate_ref(request["gate_manifest_sha256"].as_str().unwrap_or_default())?,
            "FORGE_CORRELATION_ID": validate_uid(request["correlation_id"].as_str().unwrap_or_default())?,
        }))
    }

    pub(super) fn assert_content_policy(
        &self,
        request: &Value,
        plan: &crate::publication::ci_contract::CiGatePlan,
    ) -> DeliveryResult<Option<Value>> {
        let identity_path = self
            .config
            .state_root
            .join("actions")
            .join(validate_uid(
                request["prepare_action_id"].as_str().unwrap_or_default(),
            )?)
            .join("identity-manifest.json");
        let reference = request
            .get("content_identity")
            .filter(|value| !value.is_null());
        let protocol = request["identity_protocol"].as_str().unwrap_or("legacy-v1");
        if protocol != "legacy-v1" && protocol != "content-v2" {
            return value_error("Unknown CI identity protocol");
        }
        if protocol == "legacy-v1" && reference.is_none() && !identity_path.exists() {
            return Ok(None);
        }
        let Some(reference) = reference else {
            return value_error("Saved content generation cannot downgrade to legacy");
        };
        if protocol != "content-v2" {
            return value_error("Saved content generation cannot downgrade to legacy");
        }
        let record = read_identity_snapshot(&identity_path, self.owner)?;
        ExternalCandidateIdentityProvider::validate_snapshot(&record["snapshot"], reference)?;
        let expected_scope = [
            "workflow_id",
            "project_alias",
            "source_task_id",
            "source_assignment_id",
            "source_sha256",
        ];
        let scope = &record["scope"];
        let scope_keys: Vec<&str> = match scope.as_object() {
            Some(map) => map.keys().map(String::as_str).collect(),
            None => Vec::new(),
        };
        let scope_matches = scope_keys.len() == expected_scope.len()
            && expected_scope.iter().all(|key| scope_keys.contains(key))
            && expected_scope.iter().all(|key| request[key] == scope[key]);
        if reference != &record["reference"]
            || reference["verification"]["generation"].as_str()
                != request["prepare_action_id"].as_str()
            || !scope_matches
            || record["candidate_commit"].as_str() != request["candidate_commit"].as_str()
            || record["candidate_tree"].as_str() != request["candidate_tree"].as_str()
            || record["integration_base"].as_str() != request["integration_base"].as_str()
            || record["branch_scope"].as_str() != request["branch_scope"].as_str()
            || record["profile"].as_str() != Some(plan.profile.as_str())
            || request["gate_manifest_sha256"].as_str() != record["legacy_transport"][2].as_str()
        {
            return value_error("CI content generation or source scope changed");
        }
        let verifier = sha256_hex(&read_private(
            &self.config.verifier,
            crate::publication::trusted_delivery::verifier_maximum(
                &self.config.verification_profile,
            ),
            Some(0),
        )?);
        let policy_snapshot = VerificationPolicySnapshot::parse_dict(&reference["policy"])
            .map_err(DeliveryError::value)?;
        let policy = policy_snapshot.to_dict()["policy"].clone();
        let mut expected_policy = ci_policy_body(plan, &verifier)?;
        expected_policy["protected_artifact_id"] = policy["protected_artifact_id"].clone();
        if policy != expected_policy {
            return value_error("Frozen CI policy or executor changed; create a new generation");
        }
        Ok(Some(record))
    }

    pub(super) fn submission(&mut self, request: &Value) -> DeliveryResult<(PathBuf, Value)> {
        let candidate_commit = sha(request["candidate_commit"].as_str().unwrap_or_default())?;
        let expected_main = sha(request["integration_base"].as_str().unwrap_or_default())?;
        let raw_scope = request["branch_scope"].as_str();
        let raw_branch = request["source_branch"].as_str();
        if raw_scope.is_none() && raw_branch.is_none() {
            return value_error("CI submission requires a trusted branch_scope or source_branch");
        }
        let branch_scope = if let Some(scope) = raw_scope {
            let validated = crate::publication::trusted_delivery::validate_branch_scope(
                scope,
                &candidate_commit,
                &expected_main,
            )?;
            if let Some(branch) = raw_branch {
                let expected_scope = crate::publication::trusted_delivery::derive_branch_scope(
                    &candidate_commit,
                    &expected_main,
                    Some(branch),
                )?;
                if validated != expected_scope {
                    return value_error("CI submission branch_scope does not match source_branch");
                }
            }
            validated
        } else {
            crate::publication::trusted_delivery::derive_branch_scope(
                &candidate_commit,
                &expected_main,
                raw_branch,
            )?
        };
        let contract = contract_for_config(&self.config)?;
        if request["verification_profile"]
            .as_str()
            .unwrap_or(crate::publication::ci_contract::LEGACY_PROFILE)
            != contract.profile
        {
            return value_error("CI verification profile changed");
        }
        let plan = contract.plan(&branch_scope).map_err(DeliveryError::value)?;
        self.assert_content_policy(request, &plan)?;
        let prepared = self
            .config
            .state_root
            .join("actions")
            .join(validate_uid(
                request["prepare_action_id"].as_str().unwrap_or_default(),
            )?)
            .join("candidate.bundle");
        let bundle = read_private(&prepared, 128 * 1024 * 1024, Some(self.owner))?;
        let path = self.config.spool_root.join(validate_uid(
            request["action_id"].as_str().unwrap_or_default(),
        )?);
        let jenkins_gid = (self.spool_group)("jenkins")
            .ok_or_else(|| DeliveryError::value("Unknown jenkins group".to_string()))?;
        let mut record =
            submission_request_record(request, &plan, &branch_scope, &sha256_hex(&bundle))?;
        if plan.profile == forge_ci_common::native_policy::NATIVE_PROFILE && plan.scope == "branch"
        {
            self.stamp_submission(&path, &mut record)?;
        }
        let mut encoded = canonical_bytes(&record);
        encoded.push(b'\n');
        let result = self
            .submission_files
            .execute(
                crate::publication::boot::PublicationFsRequest::PublishVerificationPacket {
                    directory: path.clone(),
                    group: jenkins_gid,
                    bundle,
                    request: encoded,
                },
            )
            .map_err(|e| match e {
                crate::publication::boot::PublicationFsError::Busy => {
                    DeliveryError::Unavailable("verifier packet is still being staged".into())
                }
                other => DeliveryError::value(other.to_string()),
            })?;
        if !matches!(
            result,
            crate::publication::boot::PublicationFsResponse::Written
        ) {
            return value_error("Verifier packet was not confirmed");
        }
        Ok((path, record))
    }

    fn stamp_submission(&self, path: &std::path::Path, record: &mut Value) -> DeliveryResult<()> {
        use forge_ci_common::stage1_evidence::{ActionRequest, STAGE1_STAMP_FIELD};

        // A committed packet is the authority for retries, even after the head advances.
        let committed = crate::publication::durable_files::verification_packet::read_committed(
            path,
        )
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::WouldBlock {
                DeliveryError::Unavailable("verifier packet is still being staged".into())
            } else {
                DeliveryError::value("Unable to inspect committed verifier packet")
            }
        })?;
        if let Some(raw) = committed {
            let previous = parse_json(&raw)?;
            if let Some(value) = previous.get(STAGE1_STAMP_FIELD) {
                ActionRequest::decode_stamp(value.clone()).map_err(DeliveryError::value)?;
                record[STAGE1_STAMP_FIELD] = value.clone();
            }
            // PublishVerificationPacket still compares the entire immutable envelope.
            return Ok(());
        }

        let Some(read_head) = &self.stage1_head else {
            return Ok(());
        };
        let project = record["project_alias"]
            .as_str()
            .ok_or_else(|| DeliveryError::value("Missing admitted verifier project"))?;
        let correlation = record["correlation_id"].as_str().unwrap_or_default();
        let head = read_head(project, correlation)?
            .ok_or_else(|| DeliveryError::value("Missing admitted Stage-1 binding"))?;
        let stamp = ActionRequest {
            action_id: record["action_id"].as_str().unwrap_or_default().into(),
            orchestration_correlation_id: correlation.into(),
            candidate_commit: record["candidate_commit"]
                .as_str()
                .unwrap_or_default()
                .into(),
            candidate_tree_sha: record["candidate_tree"].as_str().unwrap_or_default().into(),
            policy_version: head.policy_version,
            expected_version: head.expected_version,
            expected_last_seq: head.expected_last_seq,
            expected_policy_digest: Some(head.expected_policy_digest),
        };
        record[STAGE1_STAMP_FIELD] = json!(stamp);
        Ok(())
    }

    pub fn verify(
        &mut self,
        request: &Value,
        require_lease: &RequireLease,
    ) -> DeliveryResult<Value> {
        let instance = self.config.jenkins_instance.clone();
        let directory = self.action_path(request)?;
        let parameters = self.parameters(request)?;
        if directory
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return value_error("Unsafe delivery state");
        }
        let journal = directory.join("jenkins.json");
        let previous: Option<Value> = if journal.exists() {
            Some(parse_json(&read_private(
                &journal,
                65536,
                Some(self.owner),
            )?)?)
        } else {
            None
        };
        if let Some(previous) = &previous {
            if previous["parameters"] != parameters {
                return value_error("Jenkins replay intent changed");
            }
        }
        require_lease()?;
        self.directory(request)?;
        let (_submission, record) = self.submission(request)?;
        require_lease()?;
        let mut receipt = record.clone();
        receipt["provider"] = json!("jenkins");
        receipt["job"] = json!(self.config.jenkins_job);
        receipt["runner"] = json!("forge-ci-service");
        receipt["service_endpoint"] = json!(self.config.ci_service.endpoint);
        let found = match self.ci.find(&self.config.jenkins_job, &parameters) {
            Ok(found) => found,
            Err(DeliveryError::Unavailable(_)) => {
                return Ok(json!({
                    "status": "pending",
                    "receipt": receipt,
                    "summary": "Jenkins observation is unavailable; preserving the same action without resubmission.",
                }));
            }
            Err(error) => return Err(error),
        };
        let Some((kind, value)) = found else {
            if previous.is_some() {
                let mut reconciling = receipt.clone();
                reconciling["submission"] = json!("reconciling");
                return Ok(json!({
                    "status": "pending",
                    "receipt": reconciling,
                    "summary": "Reconciling the durable Jenkins submission; no duplicate was sent.",
                }));
            }
            let mut journal_record = json!({"parameters": parameters, "post_started": true});
            if let Some(instance) = &instance {
                journal_record["jenkins_instance"] = json!(instance);
            }
            require_lease()?;
            durable_json(&journal, &journal_record, 0o600)?;
            require_lease()?;
            match self.ci.submit(&parameters) {
                Ok(number) => {
                    journal_record["queue_id"] = json!(number);
                    durable_json(&journal, &journal_record, 0o600)?;
                    receipt["queue_id"] = json!(number);
                }
                Err(DeliveryError::Publication(_)) | Err(DeliveryError::Value(_)) => {
                    receipt["submission"] = json!("uncertain");
                }
                Err(error) => return Err(error),
            }
            return Ok(json!({
                "status": "pending",
                "receipt": receipt,
                "summary": "Jenkins verification submitted; awaiting its durable build record.",
            }));
        };
        if kind == "queue" {
            receipt["queue_id"] = value["id"].clone();
            return Ok(json!({
                "status": "pending",
                "receipt": receipt,
                "summary": "Jenkins verification is queued.",
            }));
        }
        receipt["build_number"] = value["number"].clone();
        receipt["queue_id"] = value["queue_id"].clone();
        receipt["run_number"] = value["number"].clone();
        // First build observation for the action: the
        // journaled build number becomes the trusted binding.
        // Later observations must equal it; the producer
        // enforces that.
        let mut journal_record = match &previous {
            Some(previous) => previous.clone(),
            None => json!({"parameters": parameters, "post_started": true}),
        };
        if let Some(instance) = &instance {
            if journal_record.get("jenkins_instance").is_none() {
                journal_record["jenkins_instance"] = json!(instance);
            }
        }
        if journal_record["build_number"] != value["number"]
            || journal_record["queue_id"] != value["queue_id"]
        {
            journal_record["build_number"] = value["number"].clone();
            journal_record["queue_id"] = value["queue_id"].clone();
            durable_json(&journal, &journal_record, 0o600)?;
        }
        if value["building"] == Value::Bool(true) {
            return Ok(json!({
                "status": "pending",
                "receipt": receipt,
                "summary": "Jenkins is running the fixed verification gates.",
            }));
        }
        receipt["result"] = value["result"].clone();
        require_lease()?;
        let result_file = self.config.results_root.join(format!(
            "{}.json",
            request["action_id"].as_str().unwrap_or_default()
        ));
        if !result_file.exists() {
            receipt["jenkins_result"] = value["result"].clone();
            return Ok(json!({
                "status": "failed",
                "receipt": receipt,
                "summary": "The finished Jenkins build has no trusted verification receipt.",
            }));
        }
        let raw = self
            .pass_files
            .execute(PassProofRead::VerificationResult { path: result_file })
            .map_err(|error| match error {
                WorkError::Store { message } => DeliveryError::value(message),
                other => DeliveryError::Unavailable(other.to_string()),
            })?;
        let result = parse_json(&raw)?;
        for key in [
            "action_id",
            "workflow_id",
            "candidate_commit",
            "candidate_tree",
            "expected_main",
            "branch_scope",
            "gate_manifest_sha256",
            "verification_profile",
            "correlation_id",
        ] {
            if result[key] != record[key] {
                return value_error("Trusted CI receipt source mismatch");
            }
        }
        let mut expected_hash = canonical_bytes(&record);
        expected_hash.push(b'\n');
        if result["request_sha256"].as_str() != Some(sha256_hex(&expected_hash).as_str()) {
            return value_error("Trusted CI receipt source mismatch");
        }
        let check_receipt_sha256 = sha256_hex(&raw);
        receipt["check_receipt_sha256"] = json!(check_receipt_sha256);
        receipt["cleanup_confirmed"] = json!(result["cleanup_confirmed"] == Value::Bool(true));
        receipt["checks"] = result["checks"].clone();
        receipt["log_sha256"] = result["log_sha256"].clone();
        receipt["failure"] = result["failure"].clone();
        if result["cache"].is_object() {
            receipt["cache"] = result["cache"].clone();
        }
        if result["stages"].is_array() {
            receipt["stages"] = result["stages"].clone();
        }
        if let Some(proof) = result.get("workspace_line_coverage") {
            receipt["workspace_line_coverage"] = proof.clone();
        }
        let checks = result["checks"].clone();
        let plan = contract_for_config(&self.config)?
            .plan(record["branch_scope"].as_str().unwrap_or_default())
            .map_err(DeliveryError::value)?;
        if plan.profile == SCOPED_PROFILE
            || crate::publication::ci_phases::is_event_profile(&plan.profile)
        {
            receipt["verification_profile"] = result["verification_profile"].clone();
            receipt["result_version"] = result["version"].clone();
            receipt["coverage"] = result["coverage"].clone();
        }
        if crate::publication::ci_phases::is_event_profile(&plan.profile)
            && result["cleanup_confirmed"] == Value::Bool(true)
        {
            // Only the protected result file can supply
            // fixed-phase witnesses. Copy exact validated
            // fields; never classify a failure from logs.
            let witness = crate::publication::verification::protected_retry_observation(
                &plan.profile,
                record["branch_scope"].as_str().unwrap_or_default(),
                Some(&result),
                Some(&check_receipt_sha256),
            )?;
            for key in ["failure_kind", "passed_kinds", "phase_results"] {
                receipt[key] = result[key].clone();
            }
            receipt["retry_observation"] = witness.unwrap_or(Value::Null);
        }
        let complete = plan.accepts_branch_pass(&result)
            && result["version"].as_i64().is_some()
            && result["version"].as_i64() == Some(plan.result_version())
            && (plan.coverage().is_none() || result["coverage"] == plan.coverage().unwrap())
            && checks.is_array()
            && checks.as_array().map(|items| items.len()) == Some(plan.checks.len())
            && checks
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .enumerate()
                .all(|(index, check)| {
                    *check
                        == json!({
                            "index": index,
                            "argv": plan.checks[index],
                            "returncode": 0,
                        })
                });
        if value["result"].as_str() == Some("SUCCESS")
            && result["status"].as_str() == Some("passed")
            && result["cleanup_confirmed"] == Value::Bool(true)
            && complete
        {
            if plan.profile == forge_ci_common::native_policy::NATIVE_PROFILE
                && plan.scope == "main"
            {
                forge_ci_common::native_policy::verify_main_release_receipt(
                    &result,
                    record["action_id"].as_str().unwrap_or_default(),
                    record["candidate_commit"].as_str().unwrap_or_default(),
                )
                .map_err(DeliveryError::value)?;
            }
            receipt["result"] = json!("SUCCESS");
            receipt["jenkins_result"] = value["result"].clone();
            let summary = if plan.profile == crate::publication::ci_contract::LEGACY_PROFILE {
                "All fixed Jenkins gates passed on the exact reviewed candidate."
            } else if plan.scope == "branch" {
                "Exact branch in-memory gates passed; browser/database were not run."
            } else {
                "Exact main gates passed, including real browser and all four zero-skip backend suites."
            };
            return Ok(json!({
                "status": "passed",
                "receipt": receipt,
                "summary": summary,
            }));
        }
        receipt["jenkins_result"] = value["result"].clone();
        let failure_text = match result.get("failure") {
            None => "checks_failed".to_string(),
            Some(Value::Null) => "None".to_string(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        let failure_text: String = failure_text.chars().take(128).collect();
        let mut summary = format!("Jenkins verification failed: {failure_text}");
        if let Some(items) = checks.as_array() {
            for check in items {
                let returncode = &check["returncode"];
                if !returncode.is_null() && returncode.as_i64() != Some(0) {
                    summary += &format!("; fixed check {}, exit {}", check["index"], returncode);
                }
            }
        }
        let log_path = self.config.results_root.join(format!(
            "{}.log",
            request["action_id"].as_str().unwrap_or_default()
        ));
        if log_path.exists() {
            let raw_log = read_private(&log_path, 64 * 1024 * 1024, Some(0))?;
            if sha256_hex(&raw_log) != result["log_sha256"].as_str().unwrap_or_default() {
                return value_error("Trusted CI log digest changed");
            }
            let tail = &raw_log[raw_log.len().saturating_sub(3072)..];
            let decoded = String::from_utf8_lossy(tail);
            let mut excerpt: String = decoded
                .chars()
                .filter(|ch| *ch == '\n' || *ch == '\t' || (*ch as u32) >= 32)
                .collect();
            if artifact_guard("ci-diagnostic.txt", excerpt.as_bytes()).is_err() {
                excerpt = "The bounded diagnostic was withheld by the artifact guard.".to_string();
            }
            summary += "\n";
            summary += &excerpt;
        }
        let summary: String = summary.chars().take(4096).collect();
        Ok(json!({
            "status": "failed",
            "receipt": receipt,
            "summary": summary,
        }))
    }

    pub fn cancel(
        &mut self,
        request: &Value,
        require_lease: &RequireLease,
    ) -> DeliveryResult<Value> {
        let mut target = request["target_request"].clone();
        target["action_id"] = json!(validate_uid(
            request["target_action_id"].as_str().unwrap_or_default()
        )?);
        target["workflow_id"] = json!(validate_uid(
            request["workflow_id"].as_str().unwrap_or_default()
        )?);
        target["project_alias"] = request["project_alias"].clone();
        if request["target_kind"].as_str() != Some("verify") {
            return value_error("Only a Jenkins verification can require process cancellation");
        }
        let submission = self
            .config
            .spool_root
            .join(target["action_id"].as_str().unwrap_or_default());
        if submission.exists() {
            if submission
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
            {
                return value_error("Unsafe cancellation spool");
            }
            durable_json(
                &submission.join("cancelled"),
                &json!({"cancel_action_id": validate_uid(request["action_id"].as_str().unwrap_or_default())?}),
                0o600,
            )?;
        }
        require_lease()?;
        let parameters = self.parameters(&target)?;
        let found = self.ci.find(&self.config.jenkins_job, &parameters)?;
        let mut receipt = json!({
            "provider": "jenkins",
            "target_action_id": target["action_id"],
        });
        let Some((kind, value)) = found else {
            // A journaled POST can be delayed or have lost
            // its acknowledgement. Keep the cancellation
            // marker and wait for an actual observation.
            let journal = self
                .config
                .state_root
                .join("actions")
                .join(target["action_id"].as_str().unwrap_or_default())
                .join("jenkins.json");
            if journal.exists() {
                let prior = parse_json(&read_private(&journal, 65536, Some(self.owner))?)?;
                let queue_id = if prior
                    .as_object()
                    .map(|object| object.contains_key("queue_id"))
                    .unwrap_or(false)
                {
                    prior["queue_id"].clone()
                } else {
                    request["target_receipt"]["queue_id"].clone()
                };
                if !queue_id.is_null() {
                    let queue_text = match &queue_id {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    if self.ci.queue_cancelled_without_build(&queue_text)? {
                        let mut cancelled = receipt.clone();
                        cancelled["queue_id"] = queue_id;
                        cancelled["process_started"] = json!(false);
                        return Ok(json!({
                            "status": "cancelled",
                            "receipt": cancelled,
                            "summary": "Jenkins confirmed queue cancellation before an executable was assigned.",
                        }));
                    }
                }
                return Ok(json!({
                    "status": "pending",
                    "receipt": receipt,
                    "summary": "Reconciling the cancelled submission before confirming process shutdown.",
                }));
            }
            receipt["process_started"] = json!(false);
            return Ok(json!({
                "status": "cancelled",
                "receipt": receipt,
                "summary": "The verification was cancelled before any Jenkins submission.",
            }));
        };
        if kind == "queue" {
            self.ci
                .stop(Some(value["id"].as_i64().unwrap_or_default()), None)?;
            let mut queued = receipt.clone();
            queued["queue_id"] = value["id"].clone();
            return Ok(json!({
                "status": "pending",
                "receipt": queued,
                "summary": "Jenkins queue cancellation requested; awaiting confirmation.",
            }));
        }
        receipt["build_number"] = value["number"].clone();
        if value["building"] == Value::Bool(true) {
            self.ci
                .stop(None, Some(value["number"].as_i64().unwrap_or_default()))?;
            return Ok(json!({
                "status": "pending",
                "receipt": receipt,
                "summary": "Jenkins process stop requested; awaiting the trusted cleanup receipt.",
            }));
        }
        let result_path = self.config.results_root.join(format!(
            "{}.json",
            target["action_id"].as_str().unwrap_or_default()
        ));
        if result_path.exists() {
            let raw = read_private(&result_path, 262144, Some(0))?;
            let result = parse_json(&raw)?;
            if result["action_id"] == target["action_id"]
                && result["cleanup_confirmed"] == Value::Bool(true)
            {
                let mut cancelled = receipt.clone();
                cancelled["cleanup_confirmed"] = json!(true);
                cancelled["check_receipt_sha256"] = json!(sha256_hex(&raw));
                return Ok(json!({
                    "status": "cancelled",
                    "receipt": cancelled,
                    "summary": "Jenkins stopped and its trusted supervisor confirmed all build processes were reaped.",
                }));
            }
        }
        Ok(json!({
            "status": "pending",
            "receipt": receipt,
            "summary": "Jenkins stopped; waiting for the trusted process cleanup receipt.",
        }))
    }
}

#[cfg(test)]
#[path = "actions_test.rs"]
mod tests;
