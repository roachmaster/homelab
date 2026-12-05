use std::path::Path;

use serde_json::{json, Value};
use uuid::Uuid;

use forge_work_worker::supervisor::unit_name;

use crate::ci_contract::{LEGACY_PROFILE, SCOPED_PROFILE};
use crate::durable_files::{effective_uid, read_private};
use crate::jenkins_lifecycle::{EventLookup, LifecycleTracker};
use crate::native_identity_provider::NativeVerificationIdentityProvider;
use crate::publication_clients::PublicationError;
use crate::trusted_delivery::{
    canonical_bytes, derive_branch_scope, native_action_id, sha as validate_sha, validate_uid,
};
use crate::verification::{
    project_verification, protected_retry_observation, VerificationMetadata, VerificationReport,
};

use super::*;

/// closure; every call fails closed.
pub(super) struct UnavailableStore;

impl NativeCiStorePort for UnavailableStore {
    fn review_renew(&mut self, _job: &Value) -> Result<bool, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn native_ci_acquire_context(&mut self, _job: &Value) -> Result<Value, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn native_ci_binding(&mut self, _job: &Value) -> Result<Value, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn native_branch_published(
        &mut self,
        _job: &Value,
        _receipt: &Value,
    ) -> Result<Value, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn native_agent_branch_published(
        &mut self,
        _job: &Value,
        _receipt: &Value,
    ) -> Result<Value, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn task_branch_scope(
        &mut self,
        _project_alias: &str,
        _task_id: &str,
    ) -> Result<Option<Value>, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
    fn record_jenkins_stage_evidence(
        &mut self,
        _evidence: &Value,
        _chunks: &[Value],
    ) -> Result<Value, PublicationError> {
        Err(err("native_ci_store_unavailable"))
    }
}

impl NativeJenkinsVerification {
    pub(super) fn take_store(&mut self) -> Box<dyn NativeCiStorePort> {
        std::mem::replace(&mut self.store, Box::new(UnavailableStore))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        job: &Value,
        repository: &Path,
    ) -> Result<Value, PublicationError> {
        let context = self.store.native_ci_acquire_context(job)?;
        let scope = self.scope(&context, job)?;
        if context.get("active") != Some(&json!(true)) {
            return Err(err("native_ci_scope_inactive"));
        }
        let head = validate_sha(&self.git.git_text(
            Some(repository),
            &["rev-parse", "HEAD"],
            false,
            60.0,
        )?)
        .map_err(|_| err("native_ci_candidate_changed"))?;
        let expected_main = validate_sha(text(job, "integration_base"))
            .map_err(|_| err("native_ci_candidate_changed"))?;
        let mut publication: Option<Value> = None;
        if self.config.native_delivery_mode == "branch-first-v1" {
            let path = self
                .delivery
                .config
                .state_root
                .join("branches")
                .join(format!(
                    "{}.json",
                    scope["review_id"].as_str().unwrap_or_default()
                ));
            let mut receipt = read_json(&path, Some(effective_uid()))?;
            let event = read_json(&path.with_extension("event.json"), Some(effective_uid()))?;
            if validate_uid(text(&event, "correlation_id")).ok().as_deref()
                != Some(text_map(&scope, "correlation_id"))
            {
                return Err(err("native_branch_event_changed"));
            }
            receipt["event_id"] = json!(validate_uid(text(&event, "event_id"))
                .map_err(|_| err("native_branch_event_changed"))?);
            if receipt.get("scope") != Some(&Value::Object(scope.clone()))
                || text(&receipt, "candidate_commit") != head
            {
                return Err(err("native_branch_identity_changed"));
            }
            publication = Some(receipt);
        }
        let mut persistent_branch: Option<String> = None;
        if let Some(provider) = &mut self.branch_provider {
            if provider.persistent_enabled() {
                if let Some(info) = provider
                    .resolve_scope_for_job(job)
                    .map_err(|error| PublicationError::new(&error.to_string()))?
                {
                    persistent_branch = Some(
                        provider
                            .branch_for_profile(
                                text_map(&scope, "project_alias"),
                                text(&info, "agent_profile"),
                            )
                            .map_err(|error| PublicationError::new(&error.to_string()))?,
                    );
                }
            }
        }
        let scoped_profile = self.contract.profile == SCOPED_PROFILE
            || crate::ci_phases::is_event_profile(&self.contract.profile);
        let source_branch: Option<String> =
            if let Some(receipt) = publication.as_ref().filter(|_| scoped_profile) {
                Some(text(receipt, "branch").to_string())
            } else if let Some(branch) = &persistent_branch {
                Some(branch.clone())
            } else if head == expected_main {
                Some("main".to_string())
            } else {
                publication
                    .as_ref()
                    .map(|receipt| text(receipt, "branch").to_string())
            };
        let branch_scope = derive_branch_scope(&head, &expected_main, source_branch.as_deref())
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let has_snapshot = self
            .identities
            .as_ref()
            .map(|identities| identities.snapshot_exists(text(job, "review_id")))
            .unwrap_or(false);
        let mut snapshot: Option<Value> = None;
        if has_snapshot {
            let mut identities = self.identities.take().expect("checked");
            let acquired = identities.acquire(job, repository, None);
            self.identities = Some(identities);
            snapshot = Some(acquired?);
        }
        let plan = match &snapshot {
            Some(snapshot) => NativeVerificationIdentityProvider::plan(snapshot)
                .map_err(|message| PublicationError::new(&message))?,
            None => self
                .contract
                .plan(&branch_scope)
                .map_err(|message| PublicationError::new(&message))?,
        };
        if scoped_profile {
            let policy_checks = job["policy"]
                .get("required_hosted_checks")
                .cloned()
                .unwrap_or(Value::Null);
            if policy_checks != json!(plan.logical_checks) {
                return Err(err("native_ci_policy_scope_changed"));
            }
            if plan.checks != self.config.checks
                || plan.required_hosted_checks() != self.config.required_hosted_checks
            {
                return Err(err("native_ci_configured_scope_changed"));
            }
        }
        let (head, tree, native_gate, source, helper, gate) =
            self.source(job, repository, Some(&branch_scope))?;
        let mut identity = Value::Object(scope.clone());
        identity["candidate_commit"] = json!(head);
        identity["candidate_tree"] = json!(tree);
        identity["native_gate_manifest_sha256"] = json!(native_gate);
        let action = native_action_id(&self.version, &identity)
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        let prepare = Uuid::parse_str(&action)
            .map(|uuid| Uuid::new_v5(&uuid, b"candidate-bundle").to_string())
            .unwrap_or_default();
        let mut request = Value::Object(scope.clone());
        request["action_id"] = json!(action);
        request["prepare_action_id"] = json!(prepare);
        request["candidate_commit"] = json!(head);
        request["candidate_tree"] = json!(tree);
        request["integration_base"] = json!(expected_main);
        request["branch_scope"] = json!(branch_scope);
        request["gate_manifest_sha256"] = json!(gate);
        if let Some(branch) = &source_branch {
            request["source_branch"] = json!(branch);
        }
        if scoped_profile {
            request["verification_profile"] = json!(self.contract.profile);
        }
        let mut binding = json!({
            "version": self.version,
            "scope": Value::Object(scope.clone()),
            "request": request,
            "native_gate_manifest_sha256": native_gate,
            "jenkins_gate_source_sha256": source,
            "verifier_sha256": helper,
            "transport_sha256": self.transport_digest()?,
        });
        if let Some(snapshot) = &snapshot {
            binding["content_identity"] = NativeVerificationIdentityProvider::reference(snapshot)
                .map_err(|error| PublicationError::new(error.code()))?;
        }
        if scoped_profile {
            binding["logical_checks"] = json!(plan.logical_checks);
            binding["policy_required_hosted_checks"] =
                job["policy"]["required_hosted_checks"].clone();
        }
        if let Some(publication) = &publication {
            binding["source_publication"] = publication.clone();
        }
        let directory = self.directory(&action)?;
        create_dir_700(&directory)?;
        let path = directory.join("native-binding.json");
        if path.exists() {
            if self.read_binding(&action)? != binding {
                return Err(err("native_ci_binding_changed"));
            }
            if directory.join("cancel-intent.json").exists() {
                return Err(err("native_ci_action_cancelled"));
            }
        } else {
            let prepared = self.directory(&prepare)?;
            create_dir_700(&prepared)?;
            let bundle = prepared.join("candidate.bundle");
            let reference = format!("refs/forge/native-ci/{action}");
            if bundle.exists()
                || bundle
                    .symlink_metadata()
                    .map(|meta| meta.file_type().is_symlink())
                    .unwrap_or(false)
            {
                read_private(&bundle, 128 * 1024 * 1024, Some(effective_uid()))
                    .map_err(|message| PublicationError::new(&message))?;
                let listed = self.git.git(
                    Some(repository),
                    &["bundle", "list-heads", &bundle.to_string_lossy()],
                    false,
                    60.0,
                )?;
                let advertised: std::collections::HashSet<String> =
                    String::from_utf8_lossy(&listed)
                        .lines()
                        .map(|line| line.to_string())
                        .collect();
                let mut expected_refs = std::collections::HashSet::new();
                expected_refs.insert(format!("{head} {reference}"));
                if binding.get("source_publication").is_some() {
                    expected_refs.insert(format!("{expected_main} {reference}-main"));
                }
                if advertised != expected_refs {
                    return Err(err("native_ci_bundle_changed"));
                }
                self.git.git(
                    Some(repository),
                    &["bundle", "verify", &bundle.to_string_lossy()],
                    false,
                    60.0,
                )?;
            } else {
                self.git.git(
                    Some(repository),
                    &["update-ref", &reference, &head],
                    false,
                    60.0,
                )?;
                let mut references = vec![reference.clone()];
                if binding.get("source_publication").is_some() {
                    self.git.git(
                        Some(repository),
                        &["update-ref", &format!("{reference}-main"), &expected_main],
                        false,
                        60.0,
                    )?;
                    references.push(format!("{reference}-main"));
                }
                let bundle_path = bundle.to_string_lossy().into_owned();
                let mut args: Vec<&str> = vec!["bundle", "create", &bundle_path];
                args.extend(references.iter().map(|reference| reference.as_str()));
                self.git.git(Some(repository), &args, false, 60.0)?;
                std::fs::set_permissions(
                    &bundle,
                    std::os::unix::fs::PermissionsExt::from_mode(0o600),
                )
                .map_err(|_| err("native_ci_bundle_changed"))?;
            }
            // Complete durable identity is present before the
            // shared driver can journal or send its first POST.
            // No native commit is rewritten.
            write_json(&path, &binding)?;
        }
        let index = self.index_path(text_map(&scope, "review_id"))?;
        let expected_index = json!({"version": self.version, "action_id": action});
        if index.exists() {
            if read_json(&index, Some(effective_uid()))? != expected_index {
                return Err(err("native_ci_review_changed"));
            }
        } else {
            write_json(&index, &expected_index)?;
        }
        Ok(binding)
    }

    pub(super) fn current(&mut self, binding: &Value) -> Result<bool, PublicationError> {
        let current = self.store.native_ci_binding(&binding["scope"])?;
        self.scope(&current, &binding["scope"])?;
        if let Some(candidate) = current.get("candidate_commit") {
            if !candidate.is_null()
                && text(&current, "candidate_commit")
                    != text(&binding["request"], "candidate_commit")
            {
                return Err(err("native_ci_candidate_changed"));
            }
        }
        Ok(current.get("active") == Some(&json!(true)))
    }

    pub(super) fn cancel_once(&mut self, binding: &Value) -> Result<bool, PublicationError> {
        let request = binding["request"].clone();
        let action = text(&request, "action_id").to_string();
        let directory = self.directory(&action)?;
        let cancellation = json!({
            "version": binding["version"],
            "action_id": action,
            "scope": binding["scope"],
        });
        let marker = directory.join("cancel-intent.json");
        if marker.exists() {
            if read_json(&marker, Some(effective_uid()))? != cancellation {
                return Err(err("native_ci_cancellation_changed"));
            }
        } else {
            write_json(&marker, &cancellation)?;
        }
        // The lease closure re-reads the two durable files: the
        // binding sidecar is publish-once and the marker is
        // write-once, so file equality is the same fence the
        // Python _read performs before any new effect.
        let binding_file = directory.join("native-binding.json");
        let binding_expected = binding.clone();
        let marker_expected = cancellation.clone();
        let require_cleanup = move || -> Result<(), crate::trusted_delivery::DeliveryError> {
            let binding_now = read_json(&binding_file, Some(effective_uid()))
                .map_err(crate::trusted_delivery::DeliveryError::Publication)?;
            let marker_now = read_json(&marker, Some(effective_uid()))
                .map_err(crate::trusted_delivery::DeliveryError::Publication)?;
            if binding_now != binding_expected || marker_now != marker_expected {
                return Err(crate::trusted_delivery::DeliveryError::Publication(err(
                    "native_ci_cancellation_changed",
                )));
            }
            Ok(())
        };
        let cancel_action = Uuid::parse_str(&action)
            .map(|uuid| Uuid::new_v5(&uuid, b"cancel").to_string())
            .unwrap_or_default();
        let result = self
            .transport
            .cancel(
                &mut self.delivery,
                &json!({
                    "action_id": cancel_action,
                    "workflow_id": request["workflow_id"],
                    "project_alias": request["project_alias"],
                    "target_kind": "verify",
                    "target_action_id": action,
                    "target_request": request,
                }),
                &require_cleanup,
            )
            .map_err(|error| PublicationError::new(&error.to_string()))?;
        write_json(&directory.join("cancel-observation.json"), &result)?;
        Ok(
            result.get("status").and_then(Value::as_str) == Some("cancelled")
                && (result["receipt"].get("cleanup_confirmed") == Some(&json!(true))
                    || result["receipt"].get("process_started") == Some(&json!(false))),
        )
    }

    pub(super) fn cancel_wait(&mut self, binding: &Value) -> bool {
        let deadline = self.now() + self.cleanup_timeout;
        loop {
            if let Ok(true) = self.cancel_once(binding) {
                return true;
            }
            if self.now() >= deadline {
                return false;
            }
            (self.wait)(0.2);
        }
    }

    pub fn quiesce(&mut self, job: &Value) -> Result<(), PublicationError> {
        let publication = validate_uid(text(job, "publication_id"))
            .map_err(|_| err("prior_verification_scope_unstopped"))?;
        let unit =
            unit_name(&publication).map_err(|_| err("prior_verification_scope_unstopped"))?;
        let proof = self
            .supervisor
            .stop(&unit)
            .map_err(|_| err("prior_verification_scope_unstopped"))?;
        if !proof.scope_stopped {
            return Err(err("prior_verification_scope_unstopped"));
        }
        Ok(())
    }

    pub(super) fn report(
        &mut self,
        binding: &Value,
        result: &Value,
        code: Option<&str>,
        cleanup: Option<bool>,
    ) -> Result<VerificationReport, PublicationError> {
        let raw_receipt = result.get("receipt").cloned().unwrap_or(Value::Null);
        let receipt = if raw_receipt.is_object() {
            raw_receipt.clone()
        } else {
            json!({})
        };
        let commands = self.commands(binding)?;
        let plan = self.plan(binding)?;
        let schema_valid = plan.profile == LEGACY_PROFILE
            || (receipt.get("verification_profile").and_then(Value::as_str)
                == Some(plan.profile.as_str())
                && is_int(receipt.get("result_version").unwrap_or(&Value::Null))
                && receipt["result_version"].as_i64() == Some(plan.result_version())
                && receipt.get("coverage") == plan.coverage().as_ref());
        let accounting = native_check_accounting(
            &commands,
            if schema_valid {
                Some(&raw_receipt)
            } else {
                None
            },
        );
        let passed = result.get("status").and_then(Value::as_str) == Some("passed")
            && accounting.complete
            && plan.accepts_line_evidence(&receipt)
            && receipt
                .get("failure")
                .map(|value| value.is_null())
                .unwrap_or(true);
        let clean = cleanup.unwrap_or(receipt.get("cleanup_confirmed") == Some(&json!(true)));
        let mut metadata = VerificationMetadata::new(commands.len() as i64);
        metadata.active_index = Some(
            accounting
                .failed_index
                .map(|index| index as i64)
                .unwrap_or(0),
        );
        let summary = result
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut inferred = if [
            "cancelled_or_timed_out",
            "verification_unavailable",
            "deadline_exceeded",
            "gate_manifest_mismatch",
            "no trusted verification receipt",
        ]
        .iter()
        .any(|needle| summary.contains(needle))
        {
            "verification_process_unavailable"
        } else {
            "verification_failed"
        };
        if !accounting.valid
            || (result.get("status").and_then(Value::as_str) == Some("passed") && !passed)
        {
            inferred = "verification_receipt_invalid";
        }
        let evidence_digest = sha256_hex(&canonical_bytes(
            &json!({"binding": binding, "receipt": raw_receipt}),
        ));
        let mut report = project_verification(
            &commands,
            code.or(if passed { None } else { Some(inferred) }),
            if passed { 0 } else { 1 },
            summary.as_bytes(),
            &evidence_digest,
            clean,
            Some(&metadata),
        );
        report.checks = accounting.checks.clone();
        if crate::ci_phases::is_event_profile(&plan.profile)
            && schema_valid
            && accounting.valid
            && clean
        {
            let witness = protected_retry_observation(
                &plan.profile,
                &plan.scope,
                Some(&receipt),
                receipt.get("check_receipt_sha256").and_then(Value::as_str),
            )
            .map_err(|message| PublicationError::new(&message))?;
            report.retry_observation = witness;
        }
        if is_int(receipt.get("build_number").unwrap_or(&Value::Null)) {
            let reference = format!(
                "Jenkins build #{} (action {}). ",
                receipt["build_number"],
                text(&binding["request"], "action_id")
            );
            report.summary = format!("{reference}{}", report.summary);
            report.findings = report
                .findings
                .iter()
                .map(|finding| {
                    let mut finding = finding.clone();
                    let existing = finding
                        .get("reproduction")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    finding["reproduction"] = json!(format!("{reference}{existing}"));
                    finding
                })
                .collect();
        }
        if receipt.get("failure").and_then(Value::as_str) == Some("main_ancestor_required") {
            report.category = "source".to_string();
            report.code = "main_ancestor_required".to_string();
            report.checks = report
                .checks
                .iter()
                .map(|check| {
                    let mut check = check.clone();
                    check["status"] = json!("not_run");
                    check
                })
                .collect();
        }
        Ok(report)
    }

    pub(super) fn lifecycle_tracker(&mut self, binding: &Value) -> Option<LifecycleTracker> {
        if self.emitter.is_none() || self.jenkins_instance.is_none() {
            return None;
        }
        let request = &binding["request"];
        let action = text(request, "action_id").to_string();
        let directory = self.directory(&action).ok()?;
        let lookup = self.event_lookup.clone().map(|arc| {
            Box::new(move |alias: &str, job: &str, sha: &str| arc(alias, job, sha))
                as Box<EventLookup>
        });
        let mut tracker = LifecycleTracker::new(
            directory,
            &action,
            text(request, "project_alias"),
            self.jenkins_instance.as_deref().unwrap_or_default(),
            &self.delivery.config.jenkins_job,
            text(request, "candidate_commit"),
            lookup,
            binding["scope"]
                .get("correlation_id")
                .and_then(Value::as_str)
                .map(|value| value.to_string()),
            request
                .get("source_branch")
                .and_then(Value::as_str)
                .map(|value| value.to_string()),
            request
                .get("branch_scope")
                .and_then(Value::as_str)
                .map(|value| value.to_string()),
        );
        let _ = tracker.reconcile();
        Some(tracker)
    }

    pub(super) fn record_cancellation(
        &self,
        tracker: &mut Option<LifecycleTracker>,
        binding: &Value,
    ) {
        let Some(tracker) = tracker.as_mut() else {
            return;
        };
        let action = text(&binding["request"], "action_id");
        let Ok(directory) = self.directory(action) else {
            return;
        };
        let path = directory.join("cancel-observation.json");
        if !path.exists() {
            return;
        }
        if let Ok(value) = read_json(&path, Some(effective_uid())) {
            tracker.observe_cancelled(&value);
        }
    }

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
        let full_receipt = receipt_sha
            .and_then(|digest| {
                protected_evidence_bytes(
                    &results_root.join(format!("{action}.json")),
                    262_144,
                    digest,
                )
            })
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| receipt.clone());
        let log_bytes = full_receipt["log_sha256"].as_str().and_then(|digest| {
            protected_evidence_bytes(
                &results_root.join(format!("{action}.log")),
                64 * 1024 * 1024,
                digest,
            )
        });
        let receipt_sha = receipt_sha
            .map(str::to_string)
            .unwrap_or_else(|| sha256_hex(&canonical_bytes(&full_receipt)));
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
        let params = crate::cicd_artifacts::StageEvidenceParams {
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
        let entries = crate::cicd_artifacts::extract_stage_evidence_from_receipt(
            &full_receipt,
            log_bytes.as_deref(),
            &params,
        );
        for (evidence, chunks) in entries {
            let _ = store.record_jenkins_stage_evidence(&evidence, &chunks);
        }
    }
}

fn protected_evidence_bytes(path: &Path, maximum: usize, expected_digest: &str) -> Option<Vec<u8>> {
    read_private(path, maximum, Some(0))
        .ok()
        .filter(|bytes| sha256_hex(bytes) == expected_digest)
}

pub(super) fn create_dir_700(path: &Path) -> Result<(), PublicationError> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(|_| err("native_ci_state_changed"))
}
