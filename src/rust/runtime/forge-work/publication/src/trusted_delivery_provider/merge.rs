//! Observe existing deliveries and fence new Git writes with exact candidate evidence.
use super::*;
use serde_json::json;

impl TrustedDeliveryPort {
    fn main_quarantine_open(&self, project: &str, branch: Option<&str>) -> DeliveryResult<bool> {
        let check = self.main_defect_check.as_ref().ok_or_else(|| {
            DeliveryError::Unavailable("Main quarantine ledger is not configured".into())
        })?;
        check(project, branch)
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
        if self.config.verification_profile == forge_ci_common::native_policy::NATIVE_PROFILE {
            let action = validate_uid(verification["action_id"].as_str().unwrap_or_default())?;
            let bytes = self
                .pass_files
                .execute(PassProofRead::RootOwned {
                    path: self.config.results_root.join(format!("{action}.json")),
                    maximum_bytes: 262144,
                })
                .map_err(|error| DeliveryError::Unavailable(error.to_string()))?;
            let protected = forge_ci_common::strict_json::strict_parse(&bytes).map_err(|_| {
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
                    forge_ci_common::native_policy::requires_workspace_line_coverage(scope)
                        == Ok(true)
                })
                || protected["verification_profile"] != self.config.verification_profile
                || protected["gate_manifest_sha256"] != request["gate_manifest_sha256"]
                || protected["cleanup_confirmed"] != true
                || protected["status"] != "passed"
                || forge_ci_common::native_policy::verify_passing_phases(
                    protected["branch_scope"].as_str().unwrap_or_default(),
                    &protected,
                )
                .is_err()
                || !forge_ci_common::workspace_coverage::qualifying_receipt(&protected)
            {
                return value_error(
                    "Native merge requires passing candidate-bound workspace line coverage",
                );
            }
        }
        let source_branch = request["source_branch"]
            .as_str()
            .filter(|branch| {
                crate::worker::agent_branch::branch_scope_for_branch(branch)
                    .ok()
                    .as_deref()
                    == verification["branch_scope"].as_str()
                    && verification["branch_scope"].as_str().is_some()
            })
            .map(|branch| format!("refs/heads/{branch}"));
        let hold = || {
            json!({
                "status": "pending",
                "receipt": request["previous_receipt"],
                "summary": "Main merge held for guardian Order-3 quarantine clearance.",
            })
        };
        if self.main_quarantine_open(&project, source_branch.as_deref())? {
            return Ok(hold());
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
        if self.main_quarantine_open(&project, source_branch.as_deref())? {
            return Ok(hold());
        }
        crate::publication::publication_clients::main_ref::update(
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
}
