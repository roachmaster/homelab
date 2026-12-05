use std::path::PathBuf;

use serde_json::{json, Value};

use crate::artifact_identity::VerificationPolicySnapshot;
use crate::ci_contract::SCOPED_PROFILE;
use crate::durable_files::{durable_json, read_private};
use crate::external_identity::{ci_policy_body, ExternalCandidateIdentityProvider};
use crate::identity_store::read_identity_snapshot;
use crate::publication_clients::artifact_guard;
use crate::trusted_delivery::{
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
        plan: &crate::ci_contract::CiGatePlan,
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
            crate::trusted_delivery::verifier_maximum(&self.config.verification_profile),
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
            let validated = crate::trusted_delivery::validate_branch_scope(
                scope,
                &candidate_commit,
                &expected_main,
            )?;
            if let Some(branch) = raw_branch {
                let expected_scope = crate::trusted_delivery::derive_branch_scope(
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
            crate::trusted_delivery::derive_branch_scope(
                &candidate_commit,
                &expected_main,
                raw_branch,
            )?
        };
        let contract = contract_for_config(&self.config)?;
        if request["verification_profile"]
            .as_str()
            .unwrap_or(crate::ci_contract::LEGACY_PROFILE)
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
        if !path.exists() {
            {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new()
                    .mode(0o750)
                    .create(&path)
                    .map_err(|error| DeliveryError::value(error.to_string()))?;
            }
            std::os::unix::fs::chown(&path, Some(self.owner), Some(jenkins_gid))
                .map_err(|error| DeliveryError::value(error.to_string()))?;
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o750))
                .map_err(|error| DeliveryError::value(error.to_string()))?;
        } else if path
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return value_error("Unsafe CI submission");
        }
        let record =
            submission_request_record(request, &plan, &branch_scope, &sha256_hex(&bundle))?;
        let request_path = path.join("request.json");
        if request_path.exists() {
            let existing = parse_json(&read_private(&request_path, 65536, Some(self.owner))?)?;
            if existing != record {
                return value_error("CI submission identity conflict");
            }
        } else {
            let bundle_path = path.join("candidate.bundle");
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut options = std::fs::OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .custom_flags(0o400000)
                    .mode(0o440);
                let mut file = options
                    .open(&bundle_path)
                    .map_err(|error| DeliveryError::value(error.to_string()))?;
                std::os::unix::fs::chown(&bundle_path, Some(self.owner), Some(jenkins_gid))
                    .map_err(|error| DeliveryError::value(error.to_string()))?;
                file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o440))
                    .map_err(|error| DeliveryError::value(error.to_string()))?;
                file.write_all(&bundle)
                    .and_then(|_| file.sync_all())
                    .map_err(|error| DeliveryError::value(error.to_string()))?;
            }
            crate::durable_files::durable_json_group(
                &request_path,
                &record,
                Some(jenkins_gid),
                0o440,
            )?;
        }
        Ok((path, record))
    }

    pub fn verify(
        &mut self,
        request: &Value,
        require_lease: &RequireLease,
    ) -> DeliveryResult<Value> {
        let instance = self.config.jenkins_instance.clone();
        let directory = self.directory(request)?;
        let parameters = self.parameters(request)?;
        let (_submission, record) = self.submission(request)?;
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
        let mut receipt = record.clone();
        receipt["provider"] = json!("jenkins");
        receipt["job"] = json!(self.config.jenkins_job);
        if let Some(ci_service) = &self.config.ci_service {
            receipt["runner"] = json!("forge-ci-service");
            receipt["service_endpoint"] = json!(ci_service.endpoint);
        }
        let found = match self.jenkins.find(&parameters) {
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
            durable_json(&journal, &journal_record, 0o600)?;
            require_lease()?;
            match self.jenkins.submit(&parameters) {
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
        if self.config.ci_service.is_some() {
            receipt["run_number"] = value["number"].clone();
        }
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
        let raw = read_private(&result_file, 262144, Some(0))?;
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
        if plan.profile == SCOPED_PROFILE || crate::ci_phases::is_event_profile(&plan.profile) {
            receipt["verification_profile"] = result["verification_profile"].clone();
            receipt["result_version"] = result["version"].clone();
            receipt["coverage"] = result["coverage"].clone();
        }
        if crate::ci_phases::is_event_profile(&plan.profile)
            && result["cleanup_confirmed"] == Value::Bool(true)
        {
            // Only the protected result file can supply
            // fixed-phase witnesses. Copy exact validated
            // fields; never classify a failure from logs.
            let witness = crate::verification::protected_retry_observation(
                &plan.profile,
                &plan.scope,
                Some(&result),
                Some(&check_receipt_sha256),
            )?;
            for key in ["failure_kind", "passed_kinds", "phase_results"] {
                receipt[key] = result[key].clone();
            }
            receipt["retry_observation"] = witness.unwrap_or(Value::Null);
        }
        let complete = plan.accepts_line_evidence(&result)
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
            receipt["result"] = json!("SUCCESS");
            receipt["jenkins_result"] = value["result"].clone();
            let summary = if plan.profile == crate::ci_contract::LEGACY_PROFILE {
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

    pub fn merge(
        &mut self,
        request: &Value,
        require_lease: &RequireLease,
    ) -> DeliveryResult<Value> {
        let project = request["project_alias"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let candidate = sha(request["candidate_commit"].as_str().unwrap_or_default())?;
        let expected = sha(request["integration_base"].as_str().unwrap_or_default())?;
        let tree = sha(request["candidate_tree"].as_str().unwrap_or_default())?;
        require_lease()?;
        let current = self.source_head(&project)?;
        let receipt = json!({
            "candidate_commit": candidate,
            "candidate_tree": tree,
            "expected_main": expected,
            "merge_commit": candidate,
            "workflow_id": validate_uid(request["workflow_id"].as_str().unwrap_or_default())?,
        });
        let verification = &request["verification"];
        if verification["result"].as_str() != Some("SUCCESS")
            || verification["candidate_commit"].as_str() != Some(candidate.as_str())
            || verification["candidate_tree"].as_str() != Some(tree.as_str())
            || request["gate_manifest_sha256"]
                .as_str()
                .is_none_or(|v| v.trim().is_empty())
            || verification["gate_manifest_sha256"] != request["gate_manifest_sha256"]
            || verification["cleanup_confirmed"].as_bool() != Some(true)
        {
            return value_error("Merge lacks an exact-source successful verification");
        }
        if self.config.verification_profile == forge_jenkins::native_policy::NATIVE_PROFILE {
            let action = validate_uid(verification["action_id"].as_str().unwrap_or_default())?;
            let bytes = self
                .pass_files
                .execute(PassProofRead::RootOwned {
                    path: self.config.results_root.join(format!("{action}.json")),
                    maximum_bytes: 262144,
                })
                .map_err(|error| DeliveryError::Unavailable(error.to_string()))?;
            let protected = forge_jenkins::strict_json::strict_parse(&bytes).map_err(|_| {
                DeliveryError::value("Invalid protected workspace coverage receipt")
            })?;
            if sha256_hex(&bytes)
                != verification["check_receipt_sha256"]
                    .as_str()
                    .unwrap_or_default()
                || protected["action_id"] != action
                || protected["workflow_id"] != request["workflow_id"]
                || protected["candidate_commit"] != candidate
                || protected["candidate_tree"] != tree
                || protected["expected_main"] != expected
                || protected["branch_scope"] != verification["branch_scope"]
                || !protected["branch_scope"].as_str().is_some_and(|scope| {
                    forge_jenkins::native_policy::requires_workspace_line_coverage(scope)
                        == Ok(true)
                })
                || protected["verification_profile"] != self.config.verification_profile
                || protected["gate_manifest_sha256"] != request["gate_manifest_sha256"]
                || protected["cleanup_confirmed"] != true
                || protected["status"] != "passed"
                || !protected["failure"].is_null()
                || !forge_jenkins::workspace_coverage::qualifying_receipt(&protected)
            {
                return value_error(
                    "Native merge requires passing candidate-bound workspace line coverage",
                );
            }
        }
        if current == candidate {
            return Ok(json!({
                "status": "merged",
                "receipt": receipt,
                "summary": "The exact verified candidate is already main.",
            }));
        }
        let project_config = self.config.projects[&project].clone();
        let repository = project_config.canonical_repo.clone();
        let remote = format!("https://github.com/{}.git", project_config.repository);
        if current != expected {
            self.git(
                Some(&repository),
                &[
                    "-c",
                    "credential.helper=!/usr/bin/gh auth git-credential",
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--",
                    &remote,
                    &current,
                ],
                None,
                None,
                45.0,
            )?;
            // Count at most one commit reachable from candidate but absent from main.
            // Both ancestry outcomes are successful Git observations. A broken
            // fetch/object database must leave the publication pending for reconciliation.
            let missing = self.git(
                Some(&repository),
                &[
                    "rev-list",
                    "--max-count=1",
                    "--count",
                    &candidate,
                    "--not",
                    &current,
                ],
                None,
                None,
                45.0,
            )?;
            let (status, summary) = match missing.as_slice() {
                b"0\n" => (
                    "merged",
                    "The exact verified candidate is already in the current main history.",
                ),
                b"1\n" => (
                    "main_changed",
                    "Main advanced; the candidate needs fresh integration and verification.",
                ),
                _ => {
                    return Err(DeliveryError::Unavailable(
                        "invalid merge ancestry observation".into(),
                    ))
                }
            };
            let mut observed = receipt.clone();
            observed["observed_main"] = json!(current);
            return Ok(json!({"status":status,"receipt":observed,"summary":summary}));
        }
        if request["observation_only"].as_bool() == Some(true) {
            let mut observed = receipt;
            let generation = request["observation_generation"]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or_else(|| DeliveryError::value("Invalid merge observation generation"))?;
            observed["observation_generation"] = json!(generation);
            observed["observed_unchanged_main"] = json!(current);
            return Ok(json!({"status":"pending","receipt":observed,
                "summary":"Main still matches the verified base. The same merge awaits fresh write admission."}));
        }
        // Only the sanitized commit and its already-public
        // main ancestry leave the quarantine. The raw
        // external author's private history never does.
        let observed_tree = self.git_text(
            Some(&repository),
            &["rev-parse", &format!("{candidate}^{{tree}}")],
            None,
            None,
            45.0,
        )?;
        if observed_tree != tree {
            return value_error("Local publication tree changed");
        }
        let reference = format!(
            "refs/heads/forge/external-candidate-{}",
            validate_uid(request["prepare_action_id"].as_str().unwrap_or_default())?
        );
        require_lease()?;
        self.git(
            Some(&repository),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "push",
                "--porcelain",
                "--no-verify",
                "--",
                &remote,
                &format!("{candidate}:{reference}"),
            ],
            None,
            None,
            45.0,
        )?;
        require_lease()?;
        let observed = self.api(&project, "GET", &format!("git/commits/{candidate}"), None)?;
        if observed["sha"].as_str() != Some(candidate.as_str())
            || observed["tree"]["sha"].as_str() != Some(tree.as_str())
        {
            return value_error("Remote candidate identity changed");
        }
        require_lease()?;
        if self.source_head(&project)? != expected {
            return Ok(json!({
                "status": "main_changed",
                "receipt": receipt,
                "summary": "Main advanced during candidate publication; fresh review and checks are required.",
            }));
        }
        require_lease()?;
        crate::publication_clients::main_ref::update(
            &project_config.repository,
            &expected,
            &candidate,
            |method, path, payload| {
                require_lease()?;
                self.github_request(method, path, payload).map_err(|error| {
                    if method == "POST" {
                        DeliveryError::Unavailable("Main update acknowledgment is uncertain".into())
                    } else {
                        error
                    }
                })
            },
        )?;
        if !matches!(self.source_head(&project), Ok(head) if head == candidate) {
            return Ok(json!({
                "status": "pending",
                "receipt": receipt,
                "summary": "Reconciling the guarded main update.",
            }));
        }
        Ok(json!({
            "status": "merged",
            "receipt": receipt,
            "summary": "The independently reviewed and Jenkins-verified candidate was merged.",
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
        let found = self.jenkins.find(&parameters)?;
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
                    if self.jenkins.queue_cancelled_without_build(&queue_text)? {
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
            self.jenkins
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
            self.jenkins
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
